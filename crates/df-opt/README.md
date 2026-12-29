# df-opt

Bayesian optimization core: saf Rust Gaussian process, tasarım optimizasyonu
(çok-amaçlı Pareto) ve Monte Carlo UQ / Sobol küresel duyarlılık işlevleri. Bağımlılık yalnız
`df-core`.

- `kernel`: Matérn 5/2 ve RBF çekirdekleri, ARD (per-birim lengthscale) desteği,
  Cholesky ile marjinal olasılığı; sayısal jitter.
- `gp`: GP kurulumu, tahmin (medyan + standart sapma) ve log marjinal olasılığı.
- `acquisition`: EI, UCB, PI ve kısıtlı cEI (maximizasyon konvansiyonu).
- `lhs`: Latin Hiperküp (LHS) örnekleme; aynı tohum → aynı örnek.
- `pareto`: çok-amaçlı Pareto cephesi (CTR vs enerji çözünürlüğü vs maliyet/ağırlık;
  tüm hedefler minimize).
- `uq`: Monte Carlo UQ / Sobol küresel duyarlılık — MC/LHS/Sobol örnekleme,
  korelasyonlu girdi örnekleme, birincil (`S_i`) ve toplam (`S_Ti`)
  duyarlılık indeksleri ve %68/%95 güven aralıkları.

## Kullanım

```bash
cargo run -p df-opt --example bayes_opt_demo
cargo run -p df-opt --example pareto_uq_demo
```

```rust
use df_opt::{ExpectedImprovement, GaussianProcess, Rbf};

fn main() -> Result<(), df_opt::OptError> {
    // 1D toy fonksiyon, RBF çekirdeği + EI.
    let xs: Vec<Vec<f64>> = (0..8).map(|i| vec![i as f64 * 0.125]).collect();
    let ys: Vec<f64> = xs.iter().map(|x| { let t = x[0] - 0.5; t * t }).collect();
    let f_best = ys.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let gp = GaussianProcess::new(&xs, &ys, Rbf::isotropic(0.5)?, 1e-6)?;
    let ei = ExpectedImprovement::new(f_best, 0.0);
    let p = gp.predict(&xs[0])?;
    println!("EI={:.4}", ei.evaluate(p.mean, p.sigma));
    Ok(())
}
```

```rust
use df_opt::{confidence_intervals, pareto_front, sample_inputs, sobol_indices, Sampling};

fn main() -> Result<(), df_opt::OptError> {
    // CTR, enerji çözünürlüğü, maliyet/ağırlık (minimize).
    let candidates = vec![vec![0.72, 0.55, 1.20], vec![0.80, 0.40, 2.10]];
    let front = pareto_front(&candidates)?;
    println!("{:?}", front.points);
    // Girdiler (MC) + S_i / S_Ti indeksleri (f(x) = x[0] + 0.5 * x[1]).
    let xs = sample_inputs(3, 16, 2, Sampling::Mcm)?;
    let idx = sobol_indices(|x: &[f64]| x[0] + 0.5 * x[1], &xs)?;
    Ok(())
}
```

## Tanım kuralları

- Tüm genel giriş noktaları panik vermez: hatalar `OptError` ile raporlanır.
- `Matérn5_2::isotropic` / `Rbf::isotropic` tekil scale ile tüm koordinatları
  ölçekler; ARD (`new`) ise `x.len() == lengthscales.len()` zorunludur.
- `GaussianProcess::new` eğitim noktaları için `x.len() == kernel.n()` kontrolü
  yapar; `predict` aynı kontrolü içerir.
- Testler sabit tohumlarla (seed) çalışır; aynı seed → aynı çıktı.
- Sınırlar: `sample_inputs`/`sample_correlated` için `n > 0`, `dim > 0`;
  `sample_correlated` için `rho ∈ [0, 1)`.
- Pareto hedef vektörleri: boş olamaz, uzunluk uyuşması, değerler finite.
- Sobol dizini radical inverse (base 2); `dim > 64` için `j >= 64`
  koordinatları sıfır olur.
- %68 aralığı merkezi kuantil `q(0.16)/q(0.84)`; %95 aralığı `q(0.025)/q(0.975)`
  (kuyruk interpolasyonu); tek değer için tüm sınır değerleri o değerdir.
- `S_Ti = 1 - S_i`; sabit fonksiyon → tüm indeksler sıfır.

## License

AGPL-3.0-or-later (workspace license)
