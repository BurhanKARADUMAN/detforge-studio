# Python SDK — Yerli Rust Paketi (`import detforge`) ve HTTP İstemcisi (`detforge_client`)

DetForge Studio iki tamamlayıcı Python arayüzü sunar:

1. **Yerli Rust-Hızlandırmalı Paket (`detforge` — PyO3 + Maturin, `abi3-py39`):** Sunucu başlatmadan doğrudan Python/Jupyter/PyTorch içinden Rust çekirdeklerini GIL serbest (`allow_threads`) ve Rayon paralel çalıştırır (`python/detforge-py/`, hazır wheel: `python/detforge-py/` (not included in the public release as prebuilt binaries)).
2. **Sıfır-Bağımlılıklı HTTP İstemcisi (`detforge_client`):** Çalışan bir `df-server` örneğine standart `urllib` üzerinden bağlanır (`tools/detforge_py/detforge_client.py`).

## A. Yerli Rust Python Paketi (`import detforge`)

### Kurulum

```bash
cd python/detforge-py && maturin develop --release
# veya kaynaktan derleme (Windows / Linux):
cd python/detforge-py && maturin build --release
```

### Hızlı Başlangıç (16 Yerli Rust Fonksiyonu)

```python
import detforge

# 1. Paralel 3B optik ışın izleme (`df-optics`) — analitik LUT veya Geant4 RealSurface 2.2 DAVIS LUT
opt = detforge.simulate_optics(crystal="lyso", finish="esr", photons=500_000, grease=True)
lut_opt = detforge.simulate_optics(crystal="lyso", finish="analytic_lut", lut_profile="analytic_polished_esr", photons=50_000)

# 2. Seyrek CSR 2B OSEM / FBP & 3B Müon PoCA tomografi
osem = detforge.reconstruct_osem2d(n=128, n_angles=180, iterations=20, n_subsets=8)
muon = detforge.reconstruct_muon3d(n=24, tracks=2000, iterations=10)

# 3. Ters Tasarım (Inverse Design) Pareto optimizasyonu (CTR vs FWHM vs Maliyet)
inv = detforge.inverse_design(energy_kev=511.0, max_ctr_ps=140.0, max_fwhm_pct=12.0, min_efficiency_pct=40.0, max_budget_usd=350.0)
print("En iyi tasarım:", inv["best"]["crystal"], inv["best"]["sipm"], inv["best"]["ctr_ps"], "ps")

# 4. ISO 10303-21 STEP AP214 3B CAD dışa aktarım + Spektroskopi + DAQ + Nötron + LOD-0
step_text = detforge.export_step(shape="hex", x_mm=6.0, z_mm=20.0, name="LYSO_Hex")
spec = detforge.spectro_analyze(isotopes=["Cs-137", "Co-60"])
rep = detforge.run_project("examples/lyso_sipm_tia.dfproj.json", "library", events=100_000)
```

Doğrulama: `pytest -v python/detforge-py/tests/test_detforge.py` (**8/8 PASS, 0,72 s**).

---

## B. HTTP İstemcisi — `detforge_client`

> Dosyalar: `tools/detforge_py/detforge_client.py` (SDK) + `tools/detforge_py/test_detforge_client.py`
> (mock sunucu birim testleri). Üçüncü taraf bağımlılık YOK; yalnızca Python standart kütüphanesi
> (`urllib`, `json`). Python 3.9+ ile çalışır (3.13'te test edildi).

## Kurulum / çalışma

SDK tek dosyadır; kurulum gerekmez, modülü içe aktarın:

```python
import sys
sys.path.insert(0, "tools/detforge_py")
from detforge_client import DetForgeClient, DetForgeError, DetForgeTimeout
```

Testleri çalıştırmak (depo kökünden):

```
python -m unittest discover -s tools/detforge_py -p "test_*.py"
```

## Temel kullanım

```python
c = DetForgeClient()  # varsayılan: http://127.0.0.1:8790 (varsayılan port)
# veya: DetForgeClient(base_url="http://127.0.0.1:8790", timeout=60)

print(c.health())            # {"ok": true, ...}
print(c.version())
print(c.catalog())           # malzeme/detektör kataloğu
print(c.examples())          # examples/ listesi
```

## Proje koşusu (job kuyruğu)

`run_project` sunucuya proje gönderir, `202` ile `{"job_id", "deduplicated", "memory"}` döner.
`lod`/`spice` sorgu parametresi olarak gider; `priority="high"` kuyrukta öncelik verir.

```python
project = {"name": "demo", "source": {"events": 1000}}
job = c.run_project(project, lod=0, spice="behavioral")
snap = c.wait_for_job(job["job_id"], timeout=600, interval=2.0)
# snap["status"]: done | failed | cancelled | error (terminal) dışındaki her
# durumda timeout'ta DetForgeTimeout fırlar.
```

Diğer kuyruk uçları: `c.job(id)`, `c.jobs()`, `c.cancel_job(id)`.

## Hata sözleşmesi

Sunucunun 2xx dışı yanıtlarında `DetForgeError` fırlar; `status` (HTTP kodu) ve
`body` (df_core `error_body` biçiminde çözümlenmiş JSON ya da ham metin) alanları doludur:

```python
try:
    c.validate({"bad": "project"})
except DetForgeError as e:
    print(e.status, e.body)  # 422 {"errors": [...]}
```

## Süpürme, optik, FEM

```python
c.sweep({...})            # POST /api/sweep (sunucu yapılandırmasına bağlı)
c.sweep_2d({...})         # POST /api/sweep-2d
c.optics({...})           # POST /api/optics
c.optics_compare({...})   # POST /api/optics/compare
c.fem({...})              # POST /api/fem
```

## DAQ / donanım, görüntüleme (eşzamanlılık), spektroskopi

```python
c.hardware_bridge({...})   # POST /api/hardware-bridge
c.hardware_live({...})      # POST /api/hardware-live
c.coinc({...})             # POST /api/coinc
c.coinc_vcd({...})         # POST /api/coinc-vcd
c.spectroscopy_analyze({...})  # POST /api/spectroscopy-analyze
c.semi_mca({...})              # POST /api/semi-mca
c.import_npes({...})           # POST /api/import-npes
```

## Koşu arşivi

```python
c.runs()                       # GET /api/runs
c.run("s1")                    # koşu meta verisi
c.run_files("s1")              # dosya listesi
raw = c.read_run_file("s1", "sweep.csv")   # bytes
zip_bytes = c.export_zip("s1")               # bytes
md = c.report_markdown("s1")                  # str
c.pin_run("s1")
```

## Workbench durum uçları

```python
c.state(); c.load_project({...}); c.save_project({...})
c.upload_file({...}); c.read_user_file({...}); c.diagnostics({...})
```

## Nötron, UQ ve genel kaçış kapağı

Bu yazımda `df-server`'da nötron taşıma veya UQ için ayrı HTTP ucu **yoktur**
(`df-neutron`/`df-spectro` crate'leri henüz workspace'te değil). Sunucu yeni uçlar
eklediğinde doğrudan:

```python
c.call("POST", "/api/yeni-uc", body={...}, query={"lod": 0})
```

## Notlar

- Varsayılan adres `http://127.0.0.1:8790`'dır (lane2 port kuralı); `df-studio serve`
  (7878) veya `df-server` (8787) ile çalışmak için `base_url`'i geçersiz kılın.
- İstemci eşzamanlıdır (blocking); uzun kuyruk beklemeleri için `wait_for_job`
  kullanın, kendi döngünüzü yazmayın.
- Birim testleri gerçek ağa değil, süreç içi mock HTTP sunucusuna (rastgele port)
  bağlanır; CI'da çevresel bağımlılık yoktur.
