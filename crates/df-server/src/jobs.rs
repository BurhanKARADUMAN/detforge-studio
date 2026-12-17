//! Single-worker job queues (one per job kind: studies, analysis scripts).
//!
//! Each queue has one worker thread that executes jobs FIFO. Queues of different kinds share
//! one job id counter, so `/api/job/{id}` is unambiguous. Cancellation is cooperative:
//! queued jobs are dropped immediately, running jobs stop at the next hook call.
use df_core::{DfError, ErrorKind};
use df_orchestrator::{RunHooks, RunOptions, StageRecord};
use df_schema::ProjectFile;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

/// Finished jobs kept in memory (queued and running jobs are never evicted).
pub const DEFAULT_RETENTION: usize = 20;
/// Maximum number of jobs waiting behind the running one.
pub const MAX_QUEUED: usize = 16;
pub const STAGE_ORDER: [&str; 6] = [
    "1_geometry",
    "2_transport",
    "3_sensor",
    "4_electronics",
    "5_analysis",
    "6_timing",
];

/// Stages of a FEM-only job (`POST /api/fem`); absent problems are skipped.
pub const FEM_STAGES: [&str; 3] = ["0_fem_heat", "0_fem_structural", "0_fem_electrostatics"];

/// Runs one study. The sink is called after each finished stage; returning `false` asks
/// the runner to stop.
pub type Runner = Arc<
    dyn Fn(&ProjectFile, &RunOptions, &mut dyn RunHooks) -> Result<Value, String> + Send + Sync,
>;

/// Runs one job of any kind.
pub type PayloadRunner<P> =
    Arc<dyn Fn(&P, &mut dyn RunHooks) -> Result<Value, String> + Send + Sync>;

/// A study job's input.
pub struct Study {
    pub project: ProjectFile,
    pub opts: RunOptions,
}

/// What a queue runs: its kind tag, stage names (for progress views) and the shared id counter.
#[derive(Clone)]
pub struct JobConfig {
    pub kind: &'static str,
    pub stages: &'static [&'static str],
    pub ids: Arc<AtomicU64>,
}

impl JobConfig {
    pub fn study(ids: Arc<AtomicU64>) -> Self {
        Self {
            kind: "study",
            stages: &STAGE_ORDER,
            ids,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Status {
    Queued,
    Running,
    Done,
    Error,
    Cancelled,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Status::Queued => "queued",
            Status::Running => "running",
            Status::Done => "done",
            Status::Error => "error",
            Status::Cancelled => "cancelled",
        }
    }

    fn is_active(self) -> bool {
        matches!(self, Status::Queued | Status::Running)
    }
}

struct Job<P> {
    id: u64,
    key: String,
    label: String,
    payload: Option<P>,
    status: Status,
    stages: Vec<StageRecord>,
    result: Option<Value>,
    error: Option<DfError>,
    cancel: bool,
    timed_out: bool,
    high: bool,
    progress: Option<StageProgress>,
    submitted: Instant,
    started: Option<Instant>,
    finished: Option<Instant>,
}

struct StageProgress {
    stage: String,
    done: u64,
    total: u64,
    since: Instant,
}

struct State<P> {
    cfg: JobConfig,
    jobs: HashMap<u64, Job<P>>,
    queue: VecDeque<u64>,
    shutdown: bool,
    /// Wall-clock limit per running job, checked at stage/progress callbacks.
    time_limit: Option<Duration>,
}

type Shared<P> = (Mutex<State<P>>, Condvar);

fn lock<P>(s: &Shared<P>) -> MutexGuard<'_, State<P>> {
    s.0.lock().unwrap_or_else(|e| e.into_inner())
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

pub struct JobManager<P = Study> {
    shared: Arc<Shared<P>>,
    retain: usize,
}

impl JobManager<Study> {
    /// Study queue with its own id counter.
    #[cfg(test)]
    pub fn new(runner: Runner, retain: usize) -> Self {
        Self::new_study(runner, retain, Arc::new(AtomicU64::new(1)))
    }

    /// Study queue sharing `ids` with other queues.
    pub fn new_study(runner: Runner, retain: usize, ids: Arc<AtomicU64>) -> Self {
        let run: PayloadRunner<Study> =
            Arc::new(move |s: &Study, h: &mut dyn RunHooks| runner(&s.project, &s.opts, h));
        Self::with_config(run, retain, JobConfig::study(ids))
    }

    /// Queues a study. Returns `(job_id, deduplicated)`; an identical active job is reused.
    #[cfg(test)]
    pub fn submit(
        &self,
        label: String,
        project: ProjectFile,
        opts: RunOptions,
        key: String,
    ) -> Result<(u64, bool), String> {
        self.submit_payload(label, Study { project, opts }, key)
    }

    pub fn submit_study_prio(
        &self,
        label: String,
        study: Study,
        key: String,
        high: bool,
    ) -> Result<(u64, bool), String> {
        self.submit_prio(label, study, key, high)
    }
}

impl<P: Send + 'static> JobManager<P> {
    pub fn with_config(runner: PayloadRunner<P>, retain: usize, cfg: JobConfig) -> Self {
        let retain = retain.max(1);
        let name = format!("df-{}-worker", cfg.kind);
        let shared: Arc<Shared<P>> = Arc::new((
            Mutex::new(State {
                cfg,
                jobs: HashMap::new(),
                queue: VecDeque::new(),
                shutdown: false,
                time_limit: None,
            }),
            Condvar::new(),
        ));
        let worker_shared = Arc::clone(&shared);
        thread::Builder::new()
            .name(name)
            .spawn(move || worker_loop(worker_shared, runner, retain))
            .expect("cannot spawn job worker thread");
        Self { shared, retain }
    }

    /// Sets the wall-clock limit for each running job (`None` = unlimited). A job over the limit
    /// is stopped at the next stage/progress callback and ends as `error` with the stages
    /// finished so far kept in its record (partial result).
    pub fn set_time_limit(&self, limit: Option<Duration>) {
        lock(&self.shared).time_limit = limit;
    }

    /// Queues a job. Returns `(job_id, deduplicated)`; an identical active job is reused.
    pub fn submit_payload(
        &self,
        label: String,
        payload: P,
        key: String,
    ) -> Result<(u64, bool), String> {
        self.submit_prio(label, payload, key, false)
    }

    /// Like [`Self::submit_payload`]; `high` jobs wait behind other high jobs but run before
    /// all normal-priority ones (a running job is never preempted).
    pub fn submit_prio(
        &self,
        label: String,
        payload: P,
        key: String,
        high: bool,
    ) -> Result<(u64, bool), String> {
        let mut st = lock(&self.shared);
        if let Some(j) = st
            .jobs
            .values()
            .find(|j| j.status.is_active() && j.key == key)
        {
            return Ok((j.id, true));
        }
        if st.queue.len() >= MAX_QUEUED {
            return Err(format!(
                "queue full ({MAX_QUEUED} jobs waiting); wait for one to finish or cancel one"
            ));
        }
        let id = st.cfg.ids.fetch_add(1, Ordering::Relaxed);
        st.jobs.insert(
            id,
            Job {
                id,
                key,
                label,
                payload: Some(payload),
                status: Status::Queued,
                stages: Vec::new(),
                result: None,
                error: None,
                cancel: false,
                timed_out: false,
                high,
                progress: None,
                submitted: Instant::now(),
                started: None,
                finished: None,
            },
        );
        let pos = if high {
            st.queue
                .iter()
                .position(|q| !st.jobs.get(q).is_some_and(|j| j.high))
                .unwrap_or(st.queue.len())
        } else {
            st.queue.len()
        };
        st.queue.insert(pos, id);
        evict(&mut st, self.retain);
        drop(st);
        self.shared.1.notify_one();
        Ok((id, false))
    }

    /// Full snapshot (stages, and the result once done).
    pub fn snapshot(&self, id: u64) -> Option<Value> {
        let st = lock(&self.shared);
        st.jobs.get(&id).map(|j| view(&st, j, true))
    }

    /// Summaries of all known jobs, newest first.
    pub fn list(&self) -> Vec<Value> {
        let st = lock(&self.shared);
        let mut jobs: Vec<&Job<P>> = st.jobs.values().collect();
        jobs.sort_by_key(|j| std::cmp::Reverse(j.id));
        jobs.into_iter().map(|j| view(&st, j, false)).collect()
    }

    /// Cancels a job. Ok("cancelled") for queued jobs, Ok("cancelling") for running ones.
    pub fn cancel(&self, id: u64) -> Result<&'static str, (u16, String)> {
        let mut st = lock(&self.shared);
        let status = st
            .jobs
            .get(&id)
            .map(|j| j.status)
            .ok_or((404, "no such job".to_string()))?;
        match status {
            Status::Queued => {
                st.queue.retain(|&q| q != id);
                if let Some(j) = st.jobs.get_mut(&id) {
                    j.status = Status::Cancelled;
                    j.payload = None;
                    j.finished = Some(Instant::now());
                }
                Ok("cancelled")
            }
            Status::Running => {
                if let Some(j) = st.jobs.get_mut(&id) {
                    j.cancel = true;
                }
                Ok("cancelling")
            }
            _ => Err((409, "job already finished".to_string())),
        }
    }
}

impl<P> Drop for JobManager<P> {
    fn drop(&mut self) {
        lock(&self.shared).shutdown = true;
        self.shared.1.notify_all();
    }
}

fn evict<P>(st: &mut State<P>, retain: usize) {
    let mut finished: Vec<u64> = st
        .jobs
        .values()
        .filter(|j| !j.status.is_active())
        .map(|j| j.id)
        .collect();
    if finished.len() <= retain {
        return;
    }
    finished.sort_unstable();
    let excess = finished.len() - retain;
    for id in finished.into_iter().take(excess) {
        st.jobs.remove(&id);
    }
}

fn view<P>(st: &State<P>, j: &Job<P>, full: bool) -> Value {
    let now = Instant::now();
    let wait_end = j.started.or(j.finished).unwrap_or(now);
    let waited_ms = ms(wait_end.saturating_duration_since(j.submitted));
    let run_ms = j
        .started
        .map(|s| ms(j.finished.unwrap_or(now).saturating_duration_since(s)));
    let queue_position = st.queue.iter().position(|&q| q == j.id).map(|p| p + 1);
    let current_stage = if j.status == Status::Running {
        st.cfg.stages.get(j.stages.len()).copied()
    } else {
        None
    };
    let progress = if j.status == Status::Running {
        j.progress.as_ref().map(|p| {
            let elapsed = now.saturating_duration_since(p.since).as_secs_f64();
            let fraction = if p.total > 0 {
                (p.done as f64 / p.total as f64).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let eta_s = (p.done > 0 && elapsed > 0.0)
                .then(|| elapsed * p.total.saturating_sub(p.done) as f64 / p.done as f64);
            json!({
                "stage": p.stage,
                "done": p.done,
                "total": p.total,
                "fraction": fraction,
                "eta_s": eta_s,
            })
        })
    } else {
        None
    };
    let mut v = json!({
        "job_id": j.id,
        "kind": st.cfg.kind,
        "label": j.label,
        "status": j.status.as_str(),
        "queue_position": queue_position,
        "current_stage": current_stage,
        "stages_done": j.stages.len(),
        "stages_total": st.cfg.stages.len(),
        "waited_ms": waited_ms,
        "run_ms": run_ms,
        "cancel_requested": j.cancel,
        "priority": if j.high { "high" } else { "normal" },
        "progress": progress,
        "error": j.error.as_ref().map(ToString::to_string),
        "error_kind": j.error.as_ref().map(|e| e.kind),
    });
    if full {
        v["stages"] = json!(j.stages);
        if let Some(r) = &j.result {
            v["result"] = r.clone();
        }
    }
    v
}

/// Feeds orchestrator events into the job record; stops the study once cancel is requested.
struct JobSink<P> {
    shared: Arc<Shared<P>>,
    id: u64,
}

impl<P> RunHooks for JobSink<P> {
    fn stage_done(&mut self, rec: &StageRecord) -> bool {
        let mut st = lock(&self.shared);
        let limit = st.time_limit;
        match st.jobs.get_mut(&self.id) {
            Some(j) => {
                j.stages.push(rec.clone());
                j.progress = None;
                check_deadline(j, limit);
                !j.cancel && !j.timed_out
            }
            None => false,
        }
    }

    fn progress(&mut self, stage: &str, done: u64, total: u64) -> bool {
        let mut st = lock(&self.shared);
        let limit = st.time_limit;
        match st.jobs.get_mut(&self.id) {
            Some(j) => {
                check_deadline(j, limit);
                let same = matches!(&j.progress, Some(p) if p.stage == stage);
                if same {
                    if let Some(p) = j.progress.as_mut() {
                        p.done = done;
                        p.total = total;
                    }
                } else {
                    j.progress = Some(StageProgress {
                        stage: stage.to_string(),
                        done,
                        total,
                        since: Instant::now(),
                    });
                }
                !j.cancel && !j.timed_out
            }
            None => false,
        }
    }
}

fn check_deadline<P>(j: &mut Job<P>, limit: Option<Duration>) {
    if let (Some(l), Some(s)) = (limit, j.started) {
        if s.elapsed() > l {
            j.timed_out = true;
        }
    }
}

fn worker_loop<P>(shared: Arc<Shared<P>>, runner: PayloadRunner<P>, retain: usize) {
    loop {
        let (id, payload) = {
            let mut st = lock(&shared);
            loop {
                if st.shutdown {
                    return;
                }
                if let Some(id) = st.queue.pop_front() {
                    if let Some(job) = st.jobs.get_mut(&id) {
                        let Some(p) = job.payload.take() else {
                            job.status = Status::Error;
                            job.error = Some(DfError::new(
                                ErrorKind::Internal,
                                "internal error: job had no payload",
                            ));
                            job.finished = Some(Instant::now());
                            continue;
                        };
                        job.status = Status::Running;
                        job.started = Some(Instant::now());
                        break (id, p);
                    }
                    continue;
                }
                st = shared.1.wait(st).unwrap_or_else(|e| e.into_inner());
            }
        };

        let mut sink = JobSink {
            shared: Arc::clone(&shared),
            id,
        };
        let outcome = catch_unwind(AssertUnwindSafe(|| runner(&payload, &mut sink)));
        drop(payload);

        let mut st = lock(&shared);
        let st_limit = st.time_limit;
        if let Some(j) = st.jobs.get_mut(&id) {
            j.finished = Some(Instant::now());
            j.progress = None;
            match outcome {
                Ok(Ok(v)) => {
                    j.status = Status::Done;
                    j.result = Some(v);
                }
                Ok(Err(_)) if j.cancel => j.status = Status::Cancelled,
                Ok(Err(_)) if j.timed_out => {
                    j.status = Status::Error;
                    let secs = st_limit.map_or(0.0, |l| l.as_secs_f64());
                    j.error = Some(DfError::new(
                        ErrorKind::Engine,
                        format!(
                            "time limit exceeded ({secs:.0} s); the job was stopped. \
                             {} stage(s) finished and are kept (partial result); reduce \
                             source.events or raise the limit",
                            j.stages.len()
                        ),
                    ));
                }
                Ok(Err(e)) => {
                    j.status = Status::Error;
                    j.error = Some(DfError::new(ErrorKind::Engine, e));
                }
                Err(_) => {
                    j.status = Status::Error;
                    j.error = Some(DfError::new(
                        ErrorKind::Internal,
                        "the job panicked; see the server console",
                    ));
                }
            }
        }
        evict(&mut st, retain);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use df_orchestrator::StageStatus;
    use std::path::Path;
    use std::sync::mpsc::{channel, Receiver};

    fn proj() -> ProjectFile {
        let p =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/lyso_sipm_tia.dfproj.json");
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    }

    fn tag(t: &str) -> RunOptions {
        RunOptions {
            lod_override: None,
            spice_preference: Some(t.to_string()),
        }
    }

    fn rec() -> StageRecord {
        StageRecord {
            stage: "x".into(),
            cache_key: "k".into(),
            status: StageStatus::Computed,
            elapsed_ms: 0.0,
        }
    }

    fn wait_until(m: &JobManager, id: u64, f: impl Fn(&Value) -> bool) -> Value {
        let t0 = Instant::now();
        loop {
            let v = m.snapshot(id).expect("job exists");
            if f(&v) {
                return v;
            }
            assert!(t0.elapsed() < Duration::from_secs(10), "timeout; last: {v}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Each job waits for one token, then records its tag.
    fn gated(order: Arc<Mutex<Vec<String>>>, rx: Receiver<()>) -> Runner {
        let rx = Mutex::new(rx);
        Arc::new(
            move |_p: &ProjectFile,
                  o: &RunOptions,
                  _s: &mut dyn RunHooks|
                  -> Result<Value, String> {
                let _ = rx.lock().unwrap().recv();
                order
                    .lock()
                    .unwrap()
                    .push(o.spice_preference.clone().unwrap_or_default());
                Ok(json!({}))
            },
        )
    }

    #[test]
    fn fifo_queue_positions_cancel_queued_and_dedup() {
        let order = Arc::new(Mutex::new(Vec::new()));
        let (tx, rx) = channel();
        let m = JobManager::new(gated(Arc::clone(&order), rx), 20);

        let (a, _) = m.submit("a".into(), proj(), tag("a"), "ka".into()).unwrap();
        wait_until(&m, a, |v| v["status"] == "running");
        let (b, _) = m.submit("b".into(), proj(), tag("b"), "kb".into()).unwrap();
        let (c, _) = m.submit("c".into(), proj(), tag("c"), "kc".into()).unwrap();
        assert_eq!(m.snapshot(b).unwrap()["queue_position"], 1);
        assert_eq!(m.snapshot(c).unwrap()["queue_position"], 2);

        // identical active job is reused, not duplicated
        assert_eq!(
            m.submit("c2".into(), proj(), tag("c"), "kc".into())
                .unwrap(),
            (c, true)
        );

        assert_eq!(m.cancel(b).unwrap(), "cancelled");
        assert_eq!(m.snapshot(c).unwrap()["queue_position"], 1);
        assert_eq!(m.cancel(b).unwrap_err().0, 409);
        assert_eq!(m.cancel(999).unwrap_err().0, 404);

        tx.send(()).unwrap();
        tx.send(()).unwrap();
        wait_until(&m, c, |v| v["status"] == "done");
        assert_eq!(
            *order.lock().unwrap(),
            vec!["a".to_string(), "c".to_string()]
        );
        assert_eq!(m.snapshot(b).unwrap()["status"], "cancelled");
    }

    #[test]
    fn running_job_cancels_at_next_stage_boundary() {
        let (tx, rx) = channel::<()>();
        let rx = Mutex::new(rx);
        let runner: Runner = Arc::new(
            move |_p: &ProjectFile,
                  _o: &RunOptions,
                  sink: &mut dyn RunHooks|
                  -> Result<Value, String> {
                for _ in 0..5 {
                    let _ = rx.lock().unwrap().recv();
                    if !sink.stage_done(&rec()) {
                        return Err("cancelled".into());
                    }
                }
                Ok(json!({}))
            },
        );
        let m = JobManager::new(runner, 20);
        let (id, _) = m.submit("x".into(), proj(), tag("x"), "k".into()).unwrap();
        tx.send(()).unwrap();
        let v = wait_until(&m, id, |v| v["stages_done"] == 1);
        assert_eq!(v["current_stage"], "2_transport");
        assert_eq!(m.cancel(id).unwrap(), "cancelling");
        tx.send(()).unwrap();
        let v = wait_until(&m, id, |v| v["status"] == "cancelled");
        assert_eq!(v["stages_done"], 2);
    }

    #[test]
    fn progress_is_reported_and_cancel_stops_inside_a_stage() {
        let runner: Runner = Arc::new(
            |_p: &ProjectFile, _o: &RunOptions, h: &mut dyn RunHooks| -> Result<Value, String> {
                for i in 0..100_000u64 {
                    if !h.progress("2_transport", i, 100_000) {
                        return Err("cancelled".into());
                    }
                    thread::sleep(Duration::from_millis(2));
                }
                Ok(json!({}))
            },
        );
        let m = JobManager::new(runner, 20);
        let (id, _) = m.submit("p".into(), proj(), tag("p"), "kp".into()).unwrap();
        let v = wait_until(&m, id, |v| v["progress"]["done"].as_u64().unwrap_or(0) >= 5);
        assert_eq!(v["progress"]["stage"], "2_transport");
        assert!(v["progress"]["fraction"].as_f64().unwrap() > 0.0);
        assert_eq!(m.cancel(id).unwrap(), "cancelling");
        let v = wait_until(&m, id, |v| v["status"] == "cancelled");
        assert!(v["progress"].is_null());
    }

    #[test]
    fn high_priority_jumps_normal_queue_but_not_running_job() {
        let order = Arc::new(Mutex::new(Vec::new()));
        let (tx, rx) = std::sync::mpsc::channel();
        let m = JobManager::new(gated(order, rx), 20);
        let (a, _) = m.submit("a".into(), proj(), tag("a"), "ka".into()).unwrap();
        wait_until(&m, a, |v| v["status"] == "running");
        let (b, _) = m.submit("b".into(), proj(), tag("b"), "kb".into()).unwrap();
        let study = |t| Study {
            project: proj(),
            opts: tag(t),
        };
        let (c, _) = m
            .submit_study_prio("c".into(), study("c"), "kc".into(), true)
            .unwrap();
        let (d, _) = m
            .submit_study_prio("d".into(), study("d"), "kd".into(), true)
            .unwrap();
        let pos = |id| m.snapshot(id).unwrap()["queue_position"].as_u64();
        assert_eq!((pos(c), pos(d), pos(b)), (Some(1), Some(2), Some(3)));
        drop(tx);
    }

    #[test]
    fn panic_marks_job_error_and_worker_survives() {
        let runner: Runner = Arc::new(
            |_p: &ProjectFile, o: &RunOptions, _s: &mut dyn RunHooks| -> Result<Value, String> {
                if o.spice_preference.as_deref() == Some("boom") {
                    panic!("boom");
                }
                Ok(json!({"ok": true}))
            },
        );
        let m = JobManager::new(runner, 20);
        let (a, _) = m
            .submit("a".into(), proj(), tag("boom"), "ka".into())
            .unwrap();
        let v = wait_until(&m, a, |v| v["status"] == "error");
        assert!(v["error"].as_str().unwrap().contains("panicked"));
        assert_eq!(v["error_kind"], "internal");
        let (b, _) = m
            .submit("b".into(), proj(), tag("fine"), "kb".into())
            .unwrap();
        let v = wait_until(&m, b, |v| v["status"] == "done");
        assert_eq!(v["result"]["ok"], true);
    }

    #[test]
    fn time_limit_stops_job_with_clear_error_and_keeps_partial_stages() {
        let runner: Runner = Arc::new(
            |_p: &ProjectFile, _o: &RunOptions, h: &mut dyn RunHooks| -> Result<Value, String> {
                for _ in 0..1000 {
                    thread::sleep(Duration::from_millis(20));
                    if !h.stage_done(&rec()) {
                        return Err("stopped".into());
                    }
                }
                Ok(json!({}))
            },
        );
        let m = JobManager::new(runner, 20);
        m.set_time_limit(Some(Duration::from_millis(100)));
        let (id, _) = m.submit("t".into(), proj(), tag("t"), "kt".into()).unwrap();
        let v = wait_until(&m, id, |v| v["status"] == "error");
        let e = v["error"].as_str().unwrap();
        assert!(e.contains("time limit exceeded"), "{e}");
        assert!(
            v["stages_done"].as_u64().unwrap() >= 1,
            "partial stages kept"
        );
        assert!(v["run_ms"].as_f64().unwrap() < 5_000.0);
        // the worker survives: a following job still runs
        m.set_time_limit(None);
        let (b, _) = m.submit("u".into(), proj(), tag("u"), "ku".into()).unwrap();
        wait_until(&m, b, |v| v["status"] != "queued");
    }

    #[test]
    fn no_time_limit_lets_slow_job_finish() {
        let runner: Runner = Arc::new(
            |_p: &ProjectFile, _o: &RunOptions, h: &mut dyn RunHooks| -> Result<Value, String> {
                for _ in 0..5 {
                    thread::sleep(Duration::from_millis(20));
                    if !h.stage_done(&rec()) {
                        return Err("stopped".into());
                    }
                }
                Ok(json!({"ok": true}))
            },
        );
        let m = JobManager::new(runner, 20);
        let (id, _) = m.submit("t".into(), proj(), tag("t"), "k".into()).unwrap();
        let v = wait_until(&m, id, |v| v["status"] == "done");
        assert_eq!(v["result"]["ok"], true);
    }

    #[test]
    fn concurrent_submits_respect_queue_cap_without_panic() {
        let (tx, rx) = channel::<()>();
        let m = Arc::new(JobManager::new(
            gated(Arc::new(Mutex::new(Vec::new())), rx),
            20,
        ));
        let (a, _) = m.submit("a".into(), proj(), tag("a"), "ka".into()).unwrap();
        wait_until(&m, a, |v| v["status"] == "running");
        let handles: Vec<_> = (0..4)
            .map(|t| {
                let m = Arc::clone(&m);
                thread::spawn(move || {
                    (0..20)
                        .filter(|i| {
                            m.submit("x".into(), proj(), tag("x"), format!("k{t}-{i}"))
                                .is_err()
                        })
                        .count()
                })
            })
            .collect();
        let rejected: usize = handles.into_iter().map(|h| h.join().unwrap()).sum();
        assert_eq!(rejected, 80 - MAX_QUEUED, "exactly the overflow is refused");
        let err = m
            .submit("y".into(), proj(), tag("y"), "ky".into())
            .unwrap_err();
        assert!(err.contains("queue full"), "{err}");
        drop(tx);
    }

    #[test]
    fn retention_keeps_only_recent_finished_jobs() {
        let runner: Runner = Arc::new(
            |_p: &ProjectFile, _o: &RunOptions, _s: &mut dyn RunHooks| -> Result<Value, String> {
                Ok(json!({}))
            },
        );
        let m = JobManager::new(runner, 5);
        let mut last = 0;
        for i in 0..12 {
            let (id, _) = m
                .submit("j".into(), proj(), tag("t"), format!("k{i}"))
                .unwrap();
            wait_until(&m, id, |v| v["status"] == "done");
            last = id;
        }
        assert!(m.list().len() <= 6, "kept {}", m.list().len());
        assert!(m.snapshot(1).is_none());
        assert!(m.snapshot(last).is_some());
        assert_eq!(m.list()[0]["job_id"], last);
    }
}
