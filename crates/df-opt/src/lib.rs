//! `df-opt` — Tasarım optimizasyonu & belirsizlik çekirdeği.
//!
//! - [`kernel`]: Gaussian process çekirdekleri — Matérn 5/2 ve RBF,
//!   ARD (per-birim lengthscale) desteği, Cholesky ile marjinal
//!   olasılığı, sayısal jitter.
//! - [`gp`]: GP kurulumu, tahmin (medyan + standart sapma) ve log
//!   marjinal olasılığı.
//! - [`acquisition`]: kazanım işlevleri — EI, UCB, PI ve kısıtlı cEI
//!   (maximizasyon konvansiyonu).
//! - [`lhs`]: Latin Hiperküp (LHS) örnekleme; aynı tohumla tekrarlanır.
//! - [`pareto`]: çok-amaçlı Pareto cephesi (ör. CTR vs enerji çözünürlüğü
//!   vs maliyet/ağırlık; tüm fonksiyonlar minimize).
//! - [`uq`]: Monte Carlo UQ / Sobol küresel duyarlılık — MC/LHS/Sobol
//!   örnekleme, korelasyonlu girdi örnekleme, birinci (`S_i`) ve toplam
//!   (`S_Ti`) duyarlılık indeksleri ve %68/%95 güven aralıkları.
//! - [`budget`]: Belirsizlik bütçesi çekirdeği — enerji FWHM, LCE, CTR,
//!   verim veya özel sonuçlar için istatistik + girdi parametresi ayrışımı,
//!   Sobol sıralaması ve kaynak etiketleme (`veri sayfası` / `kullanıcı` / `varsayım`).
//! - [`benchmarks`]: standart analitik referans işlevleri — Branin,
//!   Hartmann-6D, Ishigami (kesin varyans ayrışımı) ve ZDT1 (Pareto
//!   cephesi `f2 = 1 - sqrt(f1)`).
//!
//! Tüm genel giriş noktaları panik vermez: geçersiz yapı
//! `OptError` (Result) ile raporlanır, `unwrap`/`panic` yok.

#![allow(clippy::needless_range_loop)]

pub mod acquisition;
pub mod benchmarks;
pub mod budget;
pub mod gp;
pub mod kernel;
pub mod lhs;
pub mod pareto;
pub mod uq;

pub use acquisition::{
    ConstrainedEI, Constraint, ExpectedImprovement, ProbabilityOfImprovement, UpperConfidenceBound,
};
pub use benchmarks::{
    branin, hartmann6, ishigami, ishigami_ab, ishigami_variance, zdt1, IshigamiVariance,
    BRANIN_GLOBAL_MIN, HARTMANN6_GLOBAL_MIN, HARTMANN6_X_STAR,
};
pub use budget::{
    closed_form_linear_budget, compute_uncertainty_budget, norm_inv_cdf, ClosedFormLinearBudget,
    InputDistribution, InputParameter, ObservableKind, ParameterContribution,
    StatisticalContribution, StatisticalUncertainty, UncertaintyBudget, UncertaintyBudgetConfig,
    UncertaintySource,
};
pub use gp::{GaussianProcess, Prediction};
pub use kernel::{Kernel, Matérn5_2, Rbf};
pub use lhs::sample_lhs;
pub use pareto::{dominates, pareto_front, ParetoFront};
pub use uq::{
    confidence_intervals, mean_fix_ratio, sample_correlated, sample_inputs, sobol_indices,
    sobol_indices_saltelli, ConfidenceInterval, MeanFixRatio, Sampling, SobolIndices,
};

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptError(pub String);

impl std::fmt::Display for OptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for OptError {}

/// Result tipi (df-daq ile aynı desen).
pub type Result<T, E = OptError> = std::result::Result<T, E>;
