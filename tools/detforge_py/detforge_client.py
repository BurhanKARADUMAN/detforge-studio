"""DetForge Studio HTTP client SDK (pure stdlib, no third-party deps).

Wraps the ``df-server`` JSON API: project runs (job queue), sweeps, optics,
DAQ/hardware, coincidence/imaging, spectroscopy, runs archive and workbench
state. Default base URL is ``http://127.0.0.1:8790`` (the agent-lane port
configurable via --port or DETFORGE_URL).

Example::

    from detforge_client import DetForgeClient, DetForgeError

    c = DetForgeClient()
    print(c.health())
    job = c.run_project({"name": "demo"}, lod=0, spice="behavioral")
    result = c.wait_for_job(job["job_id"], timeout=600)

Notes:
- No dedicated HTTP endpoints exist yet for neutron transport or for
  UQ (uncertainty quantification); use the generic escape hatch
  :meth:`DetForgeClient.call` once the server exposes them, or run the
  corresponding crate locally.
- All request/response bodies are JSON unless stated otherwise; binary
  payloads (run file downloads, export.zip) come back as ``bytes``.
"""

from __future__ import annotations

import json
import time
import urllib.error
import urllib.parse
import urllib.request
from typing import Any, Dict, Optional

DEFAULT_BASE_URL = "http://127.0.0.1:8790"
DEFAULT_TIMEOUT = 30.0


class DetForgeError(Exception):
    """Raised for any non-2xx HTTP response from the server."""

    def __init__(self, status: int, body: Any, url: str = "") -> None:
        self.status = status
        self.body = body  # parsed JSON if the response was JSON, else raw str
        self.url = url
        super().__init__(f"HTTP {status} from {url}: {_short(body)}")


class DetForgeTimeout(Exception):
    """Raised when waiting for a queued job exceeds the given timeout."""


def _short(body: Any, limit: int = 200) -> str:
    if isinstance(body, str):
        text = body
    else:
        try:
            text = json.dumps(body, ensure_ascii=False, default=repr)
        except TypeError:
            text = repr(body)
    return text[:limit] + ("..." if len(text) > limit else "")


class DetForgeClient:
    """Thin, synchronous wrapper around the df-server HTTP API.

    Parameters
    ----------
    base_url:
        Server root, e.g. ``http://127.0.0.1:8790``. Trailing slash is fine.
    timeout:
        Per-request socket timeout in seconds (default 30).
    opener:
        Optional custom ``urllib.request`` opener (used by tests).
    """

    def __init__(
        self,
        base_url: str = DEFAULT_BASE_URL,
        timeout: float = DEFAULT_TIMEOUT,
        opener: Optional[urllib.request.OpenerDirector] = None,
    ) -> None:
        self.base_url = base_url.rstrip("/")
        self.timeout = timeout
        self._opener = opener

    # ------------------------------------------------------------------
    # transport
    # ------------------------------------------------------------------
    def _request(
        self,
        method: str,
        path: str,
        body: Any = None,
        query: Optional[Dict[str, Any]] = None,
        raw_response: bool = False,
    ) -> Any:
        url = self.base_url + path
        if query:
            parts = {}
            for k, v in query.items():
                if v is None:
                    continue
                if isinstance(v, bool):
                    parts[k] = "true" if v else "false"
                else:
                    parts[k] = str(v)
            if parts:
                url += "?" + urllib.parse.urlencode(parts)
        data = None
        headers = {"Accept": "*/*"}
        if body is not None:
            if isinstance(body, (bytes, bytearray)):
                data = bytes(body)
            else:
                data = json.dumps(body, ensure_ascii=False).encode("utf-8")
                headers["Content-Type"] = "application/json; charset=utf-8"
        req = urllib.request.Request(url, data=data, method=method, headers=headers)
        opener = self._opener or _default_opener()
        try:
            with opener.open(req, timeout=self.timeout) as resp:
                payload = resp.read()
        except urllib.error.HTTPError as e:
            err_body: Any = e.read()
            try:
                err_body = json.loads(err_body.decode("utf-8"))
            except (ValueError, UnicodeDecodeError):
                err_body = err_body.decode("utf-8", "replace")
            raise DetForgeError(e.code, err_body, url) from None
        if raw_response:
            return payload
        if not payload:
            return None
        return json.loads(payload.decode("utf-8"))

    def call(self, method: str, path: str, body: Any = None, query: Optional[Dict[str, Any]] = None) -> Any:
        """Generic escape hatch for endpoints the named helpers do not cover
        (e.g. future neutron/UQ routes)."""
        return self._request(method.upper(), path, body=body, query=query)

    # ------------------------------------------------------------------
    # server info
    # ------------------------------------------------------------------
    def health(self) -> Any:
        return self._request("GET", "/api/health")

    def version(self) -> Any:
        return self._request("GET", "/api/version")

    def catalog(self) -> Any:
        return self._request("GET", "/api/catalog")

    def examples(self) -> Any:
        return self._request("GET", "/api/examples")

    def get_example(self, name: str) -> Any:
        return self._request("GET", "/api/example/" + urllib.parse.quote(name, safe=""))

    def benchmarks(self) -> Any:
        return self._request("GET", "/api/benchmarks")

    def engines(self) -> Any:
        return self._request("GET", "/api/engines")

    # ------------------------------------------------------------------
    # project validation / planning / running
    # ------------------------------------------------------------------
    def validate(self, project: Any) -> Any:
        return self._request("POST", "/api/validate", body=project)

    def plan(self, project: Any, lod: Any = None, spice: Any = None) -> Any:
        return self._request("POST", "/api/plan", body=project, query={"lod": lod, "spice": spice})

    def run_project(
        self,
        project: Any,
        lod: Any = None,
        spice: Any = None,
        priority: Optional[str] = None,
        extra_query: Optional[Dict[str, Any]] = None,
    ) -> Any:
        """Submit a project run to the job queue. Returns the 202 submission
        body (``{"job_id": ..., "deduplicated": ..., "memory": ...}``)."""
        query: Dict[str, Any] = {"lod": lod, "spice": spice}
        if priority:
            query["priority"] = priority
        if extra_query:
            query.update(extra_query)
        return self._request("POST", "/api/run", body=project, query=query)

    # ------------------------------------------------------------------
    # job queue
    # ------------------------------------------------------------------
    def job(self, job_id: int) -> Any:
        return self._request("GET", f"/api/job/{job_id}")

    def jobs(self) -> Any:
        return self._request("GET", "/api/jobs")

    def cancel_job(self, job_id: int) -> Any:
        return self._request("POST", f"/api/job/{job_id}/cancel")

    def wait_for_job(
        self,
        job_id: int,
        timeout: float = 600.0,
        interval: float = 1.0,
    ) -> Any:
        """Poll ``/api/job/<id>`` until the job reaches a terminal status
        (``done``/``failed``/``cancelled``) or *timeout* seconds elapse.
        Returns the final job snapshot."""
        deadline = time.monotonic() + timeout
        terminal = {"done", "failed", "cancelled", "error"}
        while True:
            snap = self.job(job_id)
            status = snap.get("status") if isinstance(snap, dict) else None
            if status in terminal:
                return snap
            if time.monotonic() >= deadline:
                raise DetForgeTimeout(
                    f"job {job_id} still '{status}' after {timeout:.0f}s"
                )
            time.sleep(interval)

    # ------------------------------------------------------------------
    # runs archive
    # ------------------------------------------------------------------
    def runs(self) -> Any:
        return self._request("GET", "/api/runs")

    def run(self, run_id: str) -> Any:
        return self._request("GET", "/api/run/" + urllib.parse.quote(run_id, safe=""))

    def run_files(self, run_id: str) -> Any:
        return self._request("GET", f"/api/run/{urllib.parse.quote(run_id, safe='')}/files")

    def read_run_file(self, run_id: str, name: str) -> bytes:
        return self._request(
            "GET", f"/api/run/{urllib.parse.quote(run_id, safe='')}/file/{urllib.parse.quote(name, safe='')}",
            raw_response=True,
        )

    def export_zip(self, run_id: str) -> bytes:
        return self._request(
            "GET", f"/api/run/{urllib.parse.quote(run_id, safe='')}/export.zip", raw_response=True
        )

    def report(self, run_id: str) -> Any:
        return self._request("GET", f"/api/run/{urllib.parse.quote(run_id, safe='')}/report")

    def report_markdown(self, run_id: str) -> str:
        return self.read_run_file(run_id, "report.md").decode("utf-8")

    def pin_run(self, run_id: str) -> Any:
        return self._request("POST", f"/api/run/{urllib.parse.quote(run_id, safe='')}/pin")

    # ------------------------------------------------------------------
    # sweeps
    # ------------------------------------------------------------------
    def sweep(self, spec: Any) -> Any:
        """Submit a parameter sweep (endpoint availability depends on server config)."""
        return self._request("POST", "/api/sweep", body=spec)

    def sweep_2d(self, spec: Any) -> Any:
        return self._request("POST", "/api/sweep-2d", body=spec)

    # ------------------------------------------------------------------
    # optics / FEM
    # ------------------------------------------------------------------
    def optics(self, spec: Any) -> Any:
        return self._request("POST", "/api/optics", body=spec)

    def optics_compare(self, spec: Any) -> Any:
        return self._request("POST", "/api/optics/compare", body=spec)

    def fem(self, spec: Any) -> Any:
        return self._request("POST", "/api/fem", body=spec)

    # ------------------------------------------------------------------
    # DAQ / hardware
    # ------------------------------------------------------------------
    def hardware_bridge(self, spec: Any) -> Any:
        return self._request("POST", "/api/hardware-bridge", body=spec)

    def hardware_live(self, spec: Any) -> Any:
        return self._request("POST", "/api/hardware-live", body=spec)

    # ------------------------------------------------------------------
    # imaging / coincidence
    # ------------------------------------------------------------------
    def coinc(self, spec: Any) -> Any:
        return self._request("POST", "/api/coinc", body=spec)

    def coinc_vcd(self, spec: Any) -> Any:
        return self._request("POST", "/api/coinc-vcd", body=spec)

    # ------------------------------------------------------------------
    # spectroscopy
    # ------------------------------------------------------------------
    def spectroscopy_analyze(self, spec: Any) -> Any:
        return self._request("POST", "/api/spectroscopy-analyze", body=spec)

    def semi_mca(self, spec: Any) -> Any:
        return self._request("POST", "/api/semi-mca", body=spec)

    def import_npes(self, spec: Any) -> Any:
        return self._request("POST", "/api/import-npes", body=spec)

    # ------------------------------------------------------------------
    # workbench state / files
    # ------------------------------------------------------------------
    def state(self) -> Any:
        return self._request("GET", "/api/state")

    def load_project(self, spec: Any) -> Any:
        return self._request("POST", "/api/load-project", body=spec)

    def save_project(self, spec: Any) -> Any:
        return self._request("POST", "/api/save-project", body=spec)

    def upload_file(self, spec: Any) -> Any:
        return self._request("POST", "/api/upload-file", body=spec)

    def read_user_file(self, spec: Any) -> Any:
        return self._request("POST", "/api/read-user-file", body=spec)

    def diagnostics(self, spec: Any) -> Any:
        return self._request("POST", "/api/diagnostics", body=spec)


_OPENER: Optional[urllib.request.OpenerDirector] = None


def _default_opener() -> urllib.request.OpenerDirector:
    """Shared opener (connection reuse via default handlers)."""
    global _OPENER
    if _OPENER is None:
        _OPENER = urllib.request.build_opener()
    return _OPENER
