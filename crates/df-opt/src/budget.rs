//! Belirsizlik bütçesi çekirdeği (UQ.1).
//!
//! Bir dedektör sonucunun (enerji FWHM, LCE, CTR, verim veya özel analitik
//! çıktı) toplam belirsizliğini **istatistik** (Tip A / sonlu sayım) ve
//! **girdi parametresi** (Tip B / model parametreleri) bileşenlerine ayırır;
//! girdi parametrelerini Sobol duyarlılık indeksine göre en çok katkı yapandan
//! aza sıralar ve her girdi belirsizliğinin kaynağını (`veri sayfası`,
//! `kullanıcı`, `varsayım`) çıktıda raporlar. Kaynağı belirtilmeyen girdiler
//! açıkça `"varsayım"` olarak etiketlenir.
//!
//! Alt katman olarak [`crate::uq`] içindeki `sample_inputs`,
//! `sample_correlated` (Gauss kopula), `sobol_indices_saltelli` (Saltelli
//! 2010 / Jansen 1999 A, B, AB, BA matrisleri) ve `confidence_intervals`
//! işlevlerini kullanır. Tüm genel giriş noktaları panik vermez
//! (`Result<_, OptError>`).

use crate::uq::{
    confidence_intervals, sample_correlated, sample_inputs, sobol_indices_saltelli_with_ya,
    ConfidenceInterval, Sampling,
};
use crate::{OptError, Result};
use df_core::Rng;
use std::collections::HashSet;

/// Standart normal %68 merkezi kuantil sınırı: `Phi^-1(0.84)`.
const Z_68: f64 = 0.994_457_883_209_753;
/// Standart normal %95 merkezi kuantil sınırı: `Phi^-1(0.975)`.
const Z_95: f64 = 1.959_963_984_540_054;
/// Sobol-benzeri düşük-discrepancy dizisinin desteklediği azami boyut.
const MAX_SOBOL_DIM: usize = 64;

/// Girdi parametresi belirsizliğinin kaynağı.
///
/// Kaynak belirtilmediğinde (`None` veya boş metin) otomatik olarak
/// [`UncertaintySource::Assumption`] (`"varsayım"`) seçilir.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UncertaintySource {
    /// Üretici veri sayfası veya katalog verisi (`"veri sayfası"`).
    Datasheet,
    /// Kullanıcı ölçümü veya kullanıcı tarafından girilen değer (`"kullanıcı"`).
    User,
    /// Varsayım veya kaynağı belirtilmemiş değer (`"varsayım"`).
    #[default]
    Assumption,
}

impl UncertaintySource {
    /// Türkçe kaynak etiketi (`"veri sayfası"`, `"kullanıcı"`, `"varsayım"`).
    pub fn label_tr(self) -> &'static str {
        match self {
            Self::Datasheet => "veri sayfası",
            Self::User => "kullanıcı",
            Self::Assumption => "varsayım",
        }
    }

    /// İngilizce kaynak etiketi (`"datasheet"`, `"user"`, `"assumption"`).
    pub fn label_en(self) -> &'static str {
        match self {
            Self::Datasheet => "datasheet",
            Self::User => "user",
            Self::Assumption => "assumption",
        }
    }

    /// Türkçe veya İngilizce metinden kaynak türü ayrıştırır.
    ///
    /// `None` veya boş metin daima [`UncertaintySource::Assumption`] döner.
    pub fn parse(raw: Option<&str>) -> Result<Self> {
        let Some(text) = raw else {
            return Ok(Self::Assumption);
        };
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Ok(Self::Assumption);
        }
        let norm: String = trimmed
            .chars()
            .map(|c| match c {
                'İ' | 'I' => 'i',
                'ı' => 'ı',
                other => other.to_ascii_lowercase(),
            })
            .collect();
        match norm.as_str() {
            "veri sayfası" | "veri sayfasi" | "veri_sayfasi" | "datasheet" | "catalog"
            | "katalog" => Ok(Self::Datasheet),
            "kullanıcı" | "kullanici" | "user" | "measured" | "ölçüm" | "olcum" => Ok(Self::User),
            "varsayım" | "varsayim" | "assumption" | "default" | "estimated" | "tahmin" => {
                Ok(Self::Assumption)
            }
            _ => Err(OptError(format!(
                "unknown uncertainty source '{trimmed}': expected 'veri sayfası'/'datasheet', 'kullanıcı'/'user', or 'varsayım'/'assumption'"
            ))),
        }
    }
}

/// Belirsizlik bütçesi çıkarılan dedektör sonucu türü.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ObservableKind {
    /// Enerji çözünürlüğü / foto-pik FWHM.
    EnergyFwhm,
    /// Optik ışık toplama verimi (LCE).
    Lce,
    /// Çakışma zaman çözünürlüğü (CTR).
    Ctr,
    /// Algılama verimi.
    Efficiency,
    /// Özel veya analitik çıktı büyüklüğü.
    Custom(String),
}

impl ObservableKind {
    /// Türkçe görünen ad.
    pub fn label_tr(&self) -> &str {
        match self {
            Self::EnergyFwhm => "enerji FWHM",
            Self::Lce => "LCE",
            Self::Ctr => "CTR",
            Self::Efficiency => "verim",
            Self::Custom(name) => name.as_str(),
        }
    }

    /// İngilizce görünen ad.
    pub fn label_en(&self) -> &str {
        match self {
            Self::EnergyFwhm => "energy FWHM",
            Self::Lce => "LCE",
            Self::Ctr => "CTR",
            Self::Efficiency => "efficiency",
            Self::Custom(name) => name.as_str(),
        }
    }

    /// Makine tarafından okunabilir kısa anahtar.
    pub fn key(&self) -> &str {
        match self {
            Self::EnergyFwhm => "energy_fwhm",
            Self::Lce => "lce",
            Self::Ctr => "ctr",
            Self::Efficiency => "efficiency",
            Self::Custom(name) => name.as_str(),
        }
    }

    /// Sonuç için varsayılan fiziksel birim.
    pub fn default_unit(&self) -> &str {
        match self {
            Self::EnergyFwhm => "%",
            Self::Lce => "%",
            Self::Ctr => "ps",
            Self::Efficiency => "%",
            Self::Custom(_) => "",
        }
    }

    /// Türkçe veya İngilizce metinden sonuç türü ayrıştırır.
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(OptError("observable name must not be empty".into()));
        }
        let norm: String = trimmed
            .chars()
            .map(|c| match c {
                'İ' | 'I' => 'i',
                'ı' => 'ı',
                other => other.to_ascii_lowercase(),
            })
            .collect();
        match norm.as_str() {
            "energy_fwhm" | "enerji_fwhm" | "enerji fwhm" | "energy fwhm" | "fwhm"
            | "resolution" | "energy_resolution" => Ok(Self::EnergyFwhm),
            "lce" | "light_collection_efficiency" => Ok(Self::Lce),
            "ctr" | "coincidence_timing_resolution" | "timing" => Ok(Self::Ctr),
            "efficiency" | "verim" | "detection_efficiency" | "eff" => Ok(Self::Efficiency),
            _ => Ok(Self::Custom(trimmed.to_string())),
        }
    }
}

/// Bir girdi parametresinin nominal değer etrafındaki belirsizlik dağılımı.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum InputDistribution {
    /// Normal dağılım `N(nominal, sigma^2)`.
    Normal { sigma: f64 },
    /// Düzgün (dikdörtgen, GUM Tip B) dağılım `[nominal - half_width, nominal + half_width]`.
    /// Standart belirsizlik: `half_width / sqrt(3)`.
    Uniform { half_width: f64 },
    /// Simetrik üçgen dağılım `[nominal - half_width, nominal + half_width]`.
    /// Standart belirsizlik: `half_width / sqrt(6)`.
    Triangular { half_width: f64 },
}

impl InputDistribution {
    /// Dağılımın analitik standart sapması (1-sigma standart belirsizlik).
    pub fn sigma(self) -> f64 {
        match self {
            Self::Normal { sigma } => sigma,
            Self::Uniform { half_width } => half_width / 3.0_f64.sqrt(),
            Self::Triangular { half_width } => half_width / 6.0_f64.sqrt(),
        }
    }

    /// Dağılımın analitik varyansı (`sigma^2`).
    pub fn variance(self) -> f64 {
        match self {
            Self::Normal { sigma } => sigma * sigma,
            Self::Uniform { half_width } => (half_width * half_width) / 3.0,
            Self::Triangular { half_width } => (half_width * half_width) / 6.0,
        }
    }

    /// Kısa dağılım türü adı (`"normal"`, `"uniform"`, `"triangular"`).
    pub fn kind_str(self) -> &'static str {
        match self {
            Self::Normal { .. } => "normal",
            Self::Uniform { .. } => "uniform",
            Self::Triangular { .. } => "triangular",
        }
    }

    /// Birim aralıktaki `u in [0, 1]` örneğini nominal değerden sapmaya dönüştürür.
    pub fn sample_offset(self, u: f64) -> f64 {
        let uc = u.clamp(1e-12, 1.0 - 1e-12);
        match self {
            Self::Normal { sigma } => {
                if sigma == 0.0 {
                    0.0
                } else {
                    sigma * norm_inv_cdf(uc)
                }
            }
            Self::Uniform { half_width } => half_width * (2.0 * uc - 1.0),
            Self::Triangular { half_width } => {
                if uc < 0.5 {
                    half_width * ((2.0 * uc).sqrt() - 1.0)
                } else {
                    half_width * (1.0 - (2.0 * (1.0 - uc)).sqrt())
                }
            }
        }
    }

    fn validate(self, param_name: &str) -> Result<()> {
        let param = match self {
            Self::Normal { sigma } => ("sigma", sigma),
            Self::Uniform { half_width } | Self::Triangular { half_width } => {
                ("half_width", half_width)
            }
        };
        if !param.1.is_finite() || param.1 < 0.0 {
            return Err(OptError(format!(
                "parameter '{param_name}' {} must be finite and >= 0",
                param.0
            )));
        }
        Ok(())
    }
}

/// Standart normal ters CDF `Phi^-1(p)` (Acklam rasyonel yaklaşımı, göreli hata < 1.15e-9).
///
/// `p`, sayısal kararlılık için `[1e-15, 1 - 1e-15]` aralığına sıkıştırılır.
pub fn norm_inv_cdf(p: f64) -> f64 {
    const A: [f64; 6] = [
        -3.969_683_028_665_376e+01,
        2.209_460_984_245_205e+02,
        -2.759_285_104_469_687e+02,
        1.383_577_518_672_69e2,
        -3.066_479_806_614_716e+01,
        2.506_628_277_459_239e+00,
    ];
    const B: [f64; 5] = [
        -5.447_609_879_822_406e+01,
        1.615_858_368_580_409e+02,
        -1.556_989_798_598_866e+02,
        6.680_131_188_771_972e+01,
        -1.328_068_155_288_572e+01,
    ];
    const C: [f64; 6] = [
        -7.784_894_002_430_293e-03,
        -3.223_964_580_411_365e-01,
        -2.400_758_277_161_838e+00,
        -2.549_732_539_343_734e+00,
        4.374_664_141_464_968e+00,
        2.938_163_982_698_783e+00,
    ];
    const D: [f64; 4] = [
        7.784_695_709_041_462e-03,
        3.224_671_290_700_398e-01,
        2.445_134_137_142_996e+00,
        3.754_408_661_907_416e+00,
    ];
    const P_LOW: f64 = 0.02425;
    const P_HIGH: f64 = 1.0 - P_LOW;

    let pc = p.clamp(1e-15, 1.0 - 1e-15);
    if pc < P_LOW {
        let q = (-2.0 * pc.ln()).sqrt();
        let num = ((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5];
        let den = (((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0;
        num / den
    } else if pc <= P_HIGH {
        let q = pc - 0.5;
        let r = q * q;
        let num = (((((A[0] * r + A[1]) * r + A[2]) * r + A[3]) * r + A[4]) * r + A[5]) * q;
        let den = ((((B[0] * r + B[1]) * r + B[2]) * r + B[3]) * r + B[4]) * r + 1.0;
        num / den
    } else {
        let q = (-2.0 * (1.0 - pc).ln()).sqrt();
        let num = ((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5];
        let den = (((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0;
        -(num / den)
    }
}

/// Belirsizlik bütçesine giren tek bir girdi parametresi.
#[derive(Debug, Clone, PartialEq)]
pub struct InputParameter {
    /// Parametre adı (boş olamaz, listede benzersiz olmalıdır).
    pub name: String,
    /// Fiziksel birim (isteğe bağlı, boş olabilir).
    pub unit: String,
    /// Nominal (merkezi) değer.
    pub nominal: f64,
    /// Nominal değer etrafındaki belirsizlik dağılımı.
    pub distribution: InputDistribution,
    /// Belirsizlik kaynağı. `None` bırakılırsa çıktıda `"varsayım"` olarak etiketlenir.
    pub source: Option<UncertaintySource>,
    /// İsteğe bağlı kaynak notu (ör. veri sayfası sürümü veya ölçüm düzeneği).
    pub source_note: Option<String>,
}

impl InputParameter {
    /// Normal dağılımlı girdi parametresi (kaynak başlangıçta `None` -> `"varsayım"`).
    pub fn normal(name: impl Into<String>, nominal: f64, sigma: f64) -> Self {
        Self {
            name: name.into(),
            unit: String::new(),
            nominal,
            distribution: InputDistribution::Normal { sigma },
            source: None,
            source_note: None,
        }
    }

    /// Düzgün (dikdörtgen) dağılımlı girdi parametresi (`[nominal - half_width, nominal + half_width]`).
    pub fn uniform(name: impl Into<String>, nominal: f64, half_width: f64) -> Self {
        Self {
            name: name.into(),
            unit: String::new(),
            nominal,
            distribution: InputDistribution::Uniform { half_width },
            source: None,
            source_note: None,
        }
    }

    /// Simetrik üçgen dağılımlı girdi parametresi (`[nominal - half_width, nominal + half_width]`).
    pub fn triangular(name: impl Into<String>, nominal: f64, half_width: f64) -> Self {
        Self {
            name: name.into(),
            unit: String::new(),
            nominal,
            distribution: InputDistribution::Triangular { half_width },
            source: None,
            source_note: None,
        }
    }

    /// Fiziksel birim ekler.
    pub fn with_unit(mut self, unit: impl Into<String>) -> Self {
        self.unit = unit.into();
        self
    }

    /// Belirsizlik kaynağını ayarlar.
    pub fn with_source(mut self, source: UncertaintySource) -> Self {
        self.source = Some(source);
        self
    }

    /// İsteğe bağlı belirsizlik kaynağını ayarlar (`None` -> `"varsayım"`).
    pub fn with_optional_source(mut self, source: Option<UncertaintySource>) -> Self {
        self.source = source;
        self
    }

    /// Kaynak açıklaması / referans notu ekler.
    pub fn with_source_note(mut self, note: impl Into<String>) -> Self {
        let s = note.into();
        self.source_note = if s.trim().is_empty() { None } else { Some(s) };
        self
    }

    /// Çözümlenmiş kaynak (`None` -> [`UncertaintySource::Assumption`]).
    pub fn resolved_source(&self) -> UncertaintySource {
        self.source.unwrap_or(UncertaintySource::Assumption)
    }

    /// Parametrenin 1-sigma standart belirsizliği.
    pub fn sigma(&self) -> f64 {
        self.distribution.sigma()
    }

    /// Parametrenin analitik varyansı.
    pub fn variance(&self) -> f64 {
        self.distribution.variance()
    }
}

/// Sonucun istatistiksel (Tip A / sonlu sayım) belirsizlik bileşeni.
#[derive(Debug, Clone, PartialEq)]
pub struct StatisticalUncertainty {
    /// Sonuç biriminde 1-sigma istatistiksel belirsizlik (`>= 0`).
    pub sigma: f64,
    /// İsteğe bağlı açıklama (ör. `"Poisson sayım istatistiği, N=10000"`).
    pub note: Option<String>,
}

impl Default for StatisticalUncertainty {
    fn default() -> Self {
        Self::none()
    }
}

impl StatisticalUncertainty {
    /// Sıfır istatistiksel belirsizlik (yalnız girdi parametresi bütçesi için).
    pub fn none() -> Self {
        Self {
            sigma: 0.0,
            note: None,
        }
    }

    /// Doğrudan verilen 1-sigma istatistiksel belirsizlik.
    pub fn new(sigma: f64) -> Self {
        Self { sigma, note: None }
    }

    /// Açıklama notu ile 1-sigma istatistiksel belirsizlik.
    pub fn with_note(sigma: f64, note: impl Into<String>) -> Self {
        let s = note.into();
        Self {
            sigma,
            note: if s.trim().is_empty() { None } else { Some(s) },
        }
    }

    /// Poisson sayım ölçeklemesi (`sigma = |nominal| / sqrt(N)`).
    pub fn from_poisson_counts(nominal_value: f64, n_counts: u64) -> Result<Self> {
        if !nominal_value.is_finite() {
            return Err(OptError("nominal_value must be finite".into()));
        }
        if n_counts == 0 {
            return Err(OptError("n_counts must be > 0".into()));
        }
        Ok(Self {
            sigma: nominal_value.abs() / (n_counts as f64).sqrt(),
            note: Some(format!("Poisson statistics (N={n_counts})")),
        })
    }

    /// Gauss/FWHM genişlik kestiriminin sonlu sayım belirsizliği (`sigma = |fwhm| / sqrt(2 N)`).
    /// Enerji FWHM ve CTR için standart asimptotik istatistiksel belirsizliktir.
    pub fn from_fwhm_counts(fwhm: f64, n_counts: u64) -> Result<Self> {
        if !fwhm.is_finite() || fwhm < 0.0 {
            return Err(OptError("fwhm must be finite and >= 0".into()));
        }
        if n_counts == 0 {
            return Err(OptError("n_counts must be > 0".into()));
        }
        Ok(Self {
            sigma: fwhm / (2.0 * n_counts as f64).sqrt(),
            note: Some(format!("Finite-sample width statistics (N={n_counts})")),
        })
    }

    /// Binom oran istatistiği (`sigma = scale * sqrt(p * (1 - p) / N)`).
    /// LCE ve verim (oran `scale = 1.0`, yüzde `scale = 100.0`) için kullanılır.
    pub fn from_binomial_trials(fraction: f64, n_trials: u64, scale: f64) -> Result<Self> {
        if !fraction.is_finite() || !(0.0..=1.0).contains(&fraction) {
            return Err(OptError("fraction must be finite and in [0, 1]".into()));
        }
        if n_trials == 0 {
            return Err(OptError("n_trials must be > 0".into()));
        }
        if !scale.is_finite() || scale <= 0.0 {
            return Err(OptError("scale must be finite and > 0".into()));
        }
        let sigma = scale * (fraction * (1.0 - fraction) / n_trials as f64).sqrt();
        Ok(Self {
            sigma,
            note: Some(format!("Binomial statistics (N={n_trials})")),
        })
    }
}

/// Belirsizlik yayılımı yapılandırması.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UncertaintyBudgetConfig {
    /// Örnek sayısı (varsayılan `4096`; en az `2`).
    pub n_samples: usize,
    /// Deterministik tohum (MCM, LHS, korelasyonlu örnekleme ve birleşik güven aralığı için).
    pub seed: u64,
    /// [`crate::uq::Sampling`] yöntemi (varsayılan [`Sampling::Sobol`]).
    pub sampling: Sampling,
    /// Ortak faktör girdi korelasyonu `[0, 1)` (varsayılan `0.0`).
    pub rho: f64,
}

impl Default for UncertaintyBudgetConfig {
    fn default() -> Self {
        Self {
            n_samples: 4096,
            seed: 2026,
            sampling: Sampling::Sobol,
            rho: 0.0,
        }
    }
}

/// Çıktı bütçesindeki istatistiksel bileşen özeti.
#[derive(Debug, Clone, PartialEq)]
pub struct StatisticalContribution {
    /// 1-sigma istatistiksel belirsizlik.
    pub sigma: f64,
    /// İstatistiksel varyans (`sigma^2`).
    pub variance: f64,
    /// Toplam varyanstaki yüzde payı (`variance / total_variance * 100`).
    pub share_of_total_pct: f64,
    /// İsteğe bağlı açıklama notu.
    pub note: Option<String>,
}

/// Tek bir girdi parametresinin Sobol sıralı belirsizlik katkısı.
#[derive(Debug, Clone, PartialEq)]
pub struct ParameterContribution {
    /// En çok katkı yapandan aza 1-tabanlı sıra (`1` = en baskın girdi).
    pub rank: usize,
    /// Girdi vektöründeki özgün konum.
    pub input_index: usize,
    /// Parametre adı.
    pub name: String,
    /// Parametre birimi.
    pub unit: String,
    /// Nominal değer.
    pub nominal: f64,
    /// Girdi parametresinin 1-sigma standart belirsizliği.
    pub input_sigma: f64,
    /// Girdi belirsizlik dağılımı.
    pub distribution: InputDistribution,
    /// Çözümlenmiş kaynak türü (`None` girdiler [`UncertaintySource::Assumption`] olur).
    pub source: UncertaintySource,
    /// Türkçe kaynak etiketi (`"veri sayfası"`, `"kullanıcı"`, `"varsayım"`).
    pub source_label_tr: &'static str,
    /// İngilizce kaynak etiketi (`"datasheet"`, `"user"`, `"assumption"`).
    pub source_label_en: &'static str,
    /// Kaynak kullanıcı tarafından belirtilmediği için otomatik `"varsayım"` etiketi verildiyse `true`.
    pub source_was_assumed: bool,
    /// İsteğe bağlı kaynak notu.
    pub source_note: Option<String>,
    /// Birinci dereceden (ana etki) Sobol duyarlılık indeksi `S_1i` (`[0, 1]`,
    /// simetrikleştirilmiş Saltelli 2010 Denk. b tahmincisi).
    pub sobol_first: f64,
    /// Toplam etki Sobol duyarlılık indeksi `S_Ti` (`[0, 1]`,
    /// simetrikleştirilmiş Jansen 1999 / Saltelli 2010 Denk. f tahmincisi).
    pub sobol_total: f64,
    /// Bu parametreye atfedilen varyans payı (parametreler toplamı = `parameter_variance`).
    /// **Sezgisel paylaştırma**: `param_var * S_Ti / sum S_T`; gerçek varyans ayrışımı değildir.
    /// Etkileşimli modellerde (`sum S_T > 1`) etkileşim varyansı parametreler arasında bölünür
    /// ve `warnings` içine açıklama eklenir. Kesin atıf için `sobol_first`/`sobol_total` kullanın.
    pub variance: f64,
    /// Bu parametreye atfedilen 1-sigma katkı (`variance.sqrt()`).
    pub sigma: f64,
    /// Parametre kaynaklı varyanstaki yüzde payı (toplamı %100).
    pub share_of_parameter_pct: f64,
    /// Toplam varyanstaki yüzde payı (`statistical.share_of_total_pct` ile toplamı %100).
    pub share_of_total_pct: f64,
}

/// Bir sonucun (enerji FWHM, LCE, CTR, verim vb.) tam belirsizlik bütçesi.
#[derive(Debug, Clone, PartialEq)]
pub struct UncertaintyBudget {
    /// Sonuç türü.
    pub observable: ObservableKind,
    /// Sonuç birimi.
    pub unit: String,
    /// Nominal girdilerle değerlendirilen model sonucu.
    pub nominal: f64,
    /// Örneklem ortalaması.
    pub mean: f64,
    /// Toplam 1-sigma belirsizlik: `sqrt(statistical.variance + parameter_variance)`.
    pub total_sigma: f64,
    /// Toplam varyans: `statistical.variance + parameter_variance`.
    pub total_variance: f64,
    /// Göreli toplam belirsizlik (`total_sigma / |mean| * 100`), `|mean| > 0` ise.
    pub relative_total_pct: Option<f64>,
    /// İstatistiksel bileşen.
    pub statistical: StatisticalContribution,
    /// Tüm girdi parametrelerinin birleşik 1-sigma belirsizliği.
    pub parameter_sigma: f64,
    /// Tüm girdi parametrelerinin birleşik varyansı.
    pub parameter_variance: f64,
    /// Girdi parametrelerinin toplam varyanstaki birleşik yüzde payı.
    pub parameter_share_of_total_pct: f64,
    /// Ham Sobol toplam indekslerinin toplamı (`> 1.0` parametre etkileşimini gösterir).
    pub sobol_total_sum: f64,
    /// İstatistik + girdi parametreleri birleşik %68 / %95 güven aralıkları.
    pub ci: ConfidenceInterval,
    /// Yalnız girdi parametresi dağılımından gelen %68 / %95 güven aralıkları.
    pub parameter_ci: ConfidenceInterval,
    /// Sobol toplam duyarlılığına göre en çok katkı yapandan aza sıralı girdiler.
    pub parameters: Vec<ParameterContribution>,
    /// En baskın belirsizlik kaynağı (`"istatistik"` veya 1. sıradaki parametre adı).
    pub dominant_contributor: String,
    /// Kaynağı `"varsayım"` olan girdi sayısı (açıkça veya kaynaksız bırakılarak).
    pub assumption_count: usize,
    /// Kaynağı hiç belirtilmediği için otomatik `"varsayım"` etiketlenen girdi sayısı.
    pub unspecified_source_count: usize,
    /// Kullanılan örnek sayısı.
    pub n_samples: usize,
    /// Kullanılan örnekleme yöntemi.
    pub sampling: Sampling,
    /// Kullanılan girdi korelasyonu.
    pub rho: f64,
    /// Yöntem/yorum uyarıları (ör. Sobol örneklemesinde `N` ikinin kuvveti değilse
    /// veya `rho > 0` korelasyonlu girdide Sobol yorumunun sınırı).
    pub warnings: Vec<String>,
}

/// `sum S_T` bu eşiği aşarsa etkileşim var sayılır (tahminci gürültüsü payı dahil).
const INTERACTION_SUM_TOL: f64 = 1.05;

fn mean_var(values: &[f64]) -> (f64, f64) {
    let n = values.len();
    if n == 0 {
        return (0.0, 0.0);
    }
    let m = values.iter().sum::<f64>() / n as f64;
    let v = values.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / n as f64;
    (m, v)
}

fn validate_inputs(
    params: &[InputParameter],
    statistical: &StatisticalUncertainty,
    config: &UncertaintyBudgetConfig,
) -> Result<()> {
    if !statistical.sigma.is_finite() || statistical.sigma < 0.0 {
        return Err(OptError("statistical sigma must be finite and >= 0".into()));
    }
    if config.n_samples < 2 {
        return Err(OptError("n_samples must be >= 2".into()));
    }
    if !config.rho.is_finite() || !(0.0..1.0).contains(&config.rho) {
        return Err(OptError("rho must be finite and in [0, 1)".into()));
    }
    if config.sampling == Sampling::Sobol && config.rho == 0.0 && params.len() > MAX_SOBOL_DIM {
        return Err(OptError(format!(
            "Sobol sampling supports at most {MAX_SOBOL_DIM} parameters (got {}); use Lhs or Mcm",
            params.len()
        )));
    }
    let mut seen = HashSet::with_capacity(params.len());
    for p in params {
        let trimmed = p.name.trim();
        if trimmed.is_empty() {
            return Err(OptError("parameter name must not be empty".into()));
        }
        if !seen.insert(trimmed.to_string()) {
            return Err(OptError(format!("duplicate parameter name '{trimmed}'")));
        }
        if !p.nominal.is_finite() {
            return Err(OptError(format!(
                "parameter '{trimmed}' nominal value must be finite"
            )));
        }
        p.distribution.validate(trimmed)?;
    }
    Ok(())
}

/// Bir sonucun toplam belirsizliğini istatistik + girdi parametresi bileşenlerine
/// ayırır ve girdileri Sobol duyarlılığına göre en çok katkı yapandan aza sıralar.
///
/// - `observable`: sonuç büyüklüğü (enerji FWHM, LCE, CTR, verim veya özel).
/// - `unit`: sonuç birimi (`None` ise `observable.default_unit()` kullanılır).
/// - `params`: belirsiz girdi parametreleri ve kaynakları (`source: None` -> `"varsayım"`).
/// - `statistical`: sonucun 1-sigma istatistiksel belirsizliği.
/// - `config`: örnekleme sayısı, tohum, yöntem (`Sobol`/`Lhs`/`Mcm`) ve korelasyon `rho`.
/// - `model`: fiziksel girdi vektörünü (`&[f64]`, `params` sırasıyla) sonuca eşleyen fonksiyon.
pub fn compute_uncertainty_budget<F>(
    observable: ObservableKind,
    unit: Option<&str>,
    params: &[InputParameter],
    statistical: StatisticalUncertainty,
    config: UncertaintyBudgetConfig,
    model: F,
) -> Result<UncertaintyBudget>
where
    F: Fn(&[f64]) -> f64,
{
    validate_inputs(params, &statistical, &config)?;

    let resolved_unit = unit
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| observable.default_unit())
        .to_string();

    let nominal_vec: Vec<f64> = params.iter().map(|p| p.nominal).collect();
    let nominal = model(&nominal_vec);
    if !nominal.is_finite() {
        return Err(OptError(
            "model returned non-finite value at nominal inputs".into(),
        ));
    }

    let stat_var = statistical.sigma * statistical.sigma;

    // Girdi parametresi yoksa bütçe tamamen istatistiksel bileşenden oluşur.
    if params.is_empty() {
        let total_var = stat_var;
        let total_sigma = statistical.sigma;
        let stat_share = if total_var > 0.0 { 100.0 } else { 0.0 };
        let relative_total_pct =
            (nominal.abs() > 0.0).then_some(total_sigma / nominal.abs() * 100.0);
        let ci = ConfidenceInterval {
            lower68: nominal - Z_68 * total_sigma,
            upper68: nominal + Z_68 * total_sigma,
            lower95: nominal - Z_95 * total_sigma,
            upper95: nominal + Z_95 * total_sigma,
        };
        let parameter_ci = ConfidenceInterval {
            lower68: nominal,
            upper68: nominal,
            lower95: nominal,
            upper95: nominal,
        };
        let dominant = if stat_var > 0.0 {
            "istatistik".to_string()
        } else {
            "yok".to_string()
        };
        return Ok(UncertaintyBudget {
            observable,
            unit: resolved_unit,
            nominal,
            mean: nominal,
            total_sigma,
            total_variance: total_var,
            relative_total_pct,
            statistical: StatisticalContribution {
                sigma: statistical.sigma,
                variance: stat_var,
                share_of_total_pct: stat_share,
                note: statistical.note,
            },
            parameter_sigma: 0.0,
            parameter_variance: 0.0,
            parameter_share_of_total_pct: 0.0,
            sobol_total_sum: 0.0,
            ci,
            parameter_ci,
            parameters: Vec::new(),
            dominant_contributor: dominant,
            assumption_count: 0,
            unspecified_source_count: 0,
            n_samples: config.n_samples,
            sampling: config.sampling,
            rho: config.rho,
            warnings: Vec::new(),
        });
    }

    let dim = params.len();
    let mut warnings: Vec<String> = Vec::new();
    if config.rho > 0.0 {
        warnings.push(format!(
            "Correlated inputs (rho = {:.3}) use Gaussian-copula sampling; total variance and confidence intervals reflect the correlation, but Saltelli/Jansen Sobol indices (S_1, S_T) and per-parameter shares assume independent inputs when resampling X_i and are only an approximate reference.",
            config.rho
        ));
    } else if config.sampling == Sampling::Sobol && !config.n_samples.is_power_of_two() {
        let lower_pow2 = 1usize << (usize::BITS - 1 - config.n_samples.leading_zeros());
        let nearest = match config.n_samples.checked_next_power_of_two() {
            Some(upper_pow2) => format!("{lower_pow2} or {upper_pow2}"),
            None => format!("{lower_pow2}"),
        };
        warnings.push(format!(
            "Sobol low-discrepancy sampling recommends a power-of-two n_samples for balanced base-2 stratification (got {}; nearest powers of two: {}).",
            config.n_samples, nearest
        ));
    }

    let seed_b = config.seed ^ 0x9E37_79B9_7F4A_7C15;
    let (unit_a, unit_b) = if config.rho > 0.0 {
        let a = sample_correlated(config.seed, config.n_samples, dim, config.rho)?;
        let b = sample_correlated(seed_b, config.n_samples, dim, config.rho)?;
        (a, b)
    } else if config.sampling == Sampling::Sobol {
        let ab = sample_inputs(config.seed, config.n_samples, 2 * dim, Sampling::Sobol)?;
        let mut a = Vec::with_capacity(config.n_samples);
        let mut b = Vec::with_capacity(config.n_samples);
        for row in ab {
            a.push(row[..dim].to_vec());
            b.push(row[dim..].to_vec());
        }
        (a, b)
    } else {
        let a = sample_inputs(config.seed, config.n_samples, dim, config.sampling)?;
        let b = sample_inputs(seed_b, config.n_samples, dim, config.sampling)?;
        (a, b)
    };

    let map_unit = |unit_rows: &[Vec<f64>]| -> Vec<Vec<f64>> {
        unit_rows
            .iter()
            .map(|u| {
                u.iter()
                    .enumerate()
                    .map(|(j, &uj)| params[j].nominal + params[j].distribution.sample_offset(uj))
                    .collect()
            })
            .collect()
    };
    let xs_a = map_unit(&unit_a);
    let xs_b = map_unit(&unit_b);

    let ys: Vec<f64> = xs_a.iter().map(|x| model(x)).collect();
    if ys.iter().any(|y| !y.is_finite()) {
        return Err(OptError(
            "model returned non-finite value during uncertainty sampling".into(),
        ));
    }

    let (mean, param_var) = mean_var(&ys);
    let param_sigma = param_var.sqrt();
    let total_var = stat_var + param_var;
    let total_sigma = total_var.sqrt();

    let parameter_ci = confidence_intervals(&ys);
    let ci = if statistical.sigma <= 0.0 {
        parameter_ci
    } else if param_var <= 0.0 {
        ConfidenceInterval {
            lower68: mean - Z_68 * statistical.sigma,
            upper68: mean + Z_68 * statistical.sigma,
            lower95: mean - Z_95 * statistical.sigma,
            upper95: mean + Z_95 * statistical.sigma,
        }
    } else {
        let mut rng = Rng::stream(config.seed, 0x57A7_1571_C500);
        let ys_total: Vec<f64> = ys
            .iter()
            .map(|&y| y + rng.next_normal(0.0, statistical.sigma))
            .collect();
        confidence_intervals(&ys_total)
    };

    // Gerçek varyans tabanlı Sobol indeksleri: simetrikleştirilmiş Saltelli (2010,
    // Denk. b) birinci derece S_1 ve Jansen (1999, Denk. f) toplam etki S_T.
    let sobol = sobol_indices_saltelli_with_ya(&model, &xs_a, &xs_b, &ys)?;
    let sobol_firsts = sobol.s_first;
    let sobol_totals = sobol.s_total;

    let sobol_total_sum: f64 = sobol_totals.iter().sum();
    if sobol_total_sum > INTERACTION_SUM_TOL {
        warnings.push(format!(
            "Interaction detected (sum S_T = {sobol_total_sum:.3} > 1): per-parameter variance/sigma/share values are a heuristic allocation (param_var * S_Ti / sum S_T), not an exact variance decomposition; interaction variance is split across the interacting parameters and shares can be inconsistent with S_1. Use S_1 and S_T for rigorous attribution."
        ));
    }
    let stat_share = if total_var > 0.0 {
        (stat_var / total_var) * 100.0
    } else {
        0.0
    };
    let param_share_total = if total_var > 0.0 {
        (param_var / total_var) * 100.0
    } else {
        0.0
    };

    let mut assumption_count = 0usize;
    let mut unspecified_source_count = 0usize;
    let mut contributions: Vec<ParameterContribution> = Vec::with_capacity(dim);

    for (i, p) in params.iter().enumerate() {
        let resolved_source = p.resolved_source();
        let source_was_assumed = p.source.is_none();
        if resolved_source == UncertaintySource::Assumption {
            assumption_count += 1;
        }
        if source_was_assumed {
            unspecified_source_count += 1;
        }

        let st = sobol_totals[i];
        let s1 = sobol_firsts[i];
        let weight = if sobol_total_sum > 0.0 {
            st / sobol_total_sum
        } else {
            0.0
        };
        let variance = param_var * weight;
        let sigma = variance.sqrt();
        let share_of_parameter_pct = weight * 100.0;
        let share_of_total_pct = if total_var > 0.0 {
            (variance / total_var) * 100.0
        } else {
            0.0
        };

        contributions.push(ParameterContribution {
            rank: 0,
            input_index: i,
            name: p.name.trim().to_string(),
            unit: p.unit.clone(),
            nominal: p.nominal,
            input_sigma: p.sigma(),
            distribution: p.distribution,
            source: resolved_source,
            source_label_tr: resolved_source.label_tr(),
            source_label_en: resolved_source.label_en(),
            source_was_assumed,
            source_note: p.source_note.clone(),
            sobol_first: s1,
            sobol_total: st,
            variance,
            sigma,
            share_of_parameter_pct,
            share_of_total_pct,
        });
    }

    // Sobol toplam duyarlılığına göre en çok katkı yapandan aza sırala.
    contributions.sort_by(|a, b| {
        b.sobol_total
            .total_cmp(&a.sobol_total)
            .then_with(|| b.sobol_first.total_cmp(&a.sobol_first))
            .then_with(|| a.input_index.cmp(&b.input_index))
    });
    for (idx, c) in contributions.iter_mut().enumerate() {
        c.rank = idx + 1;
    }

    let dominant_contributor = if total_var <= 0.0 {
        "yok".to_string()
    } else if let Some(top) = contributions.first() {
        if stat_var >= top.variance {
            "istatistik".to_string()
        } else {
            top.name.clone()
        }
    } else {
        "istatistik".to_string()
    };

    let relative_total_pct = (mean.abs() > 0.0).then_some(total_sigma / mean.abs() * 100.0);

    Ok(UncertaintyBudget {
        observable,
        unit: resolved_unit,
        nominal,
        mean,
        total_sigma,
        total_variance: total_var,
        relative_total_pct,
        statistical: StatisticalContribution {
            sigma: statistical.sigma,
            variance: stat_var,
            share_of_total_pct: stat_share,
            note: statistical.note,
        },
        parameter_sigma: param_sigma,
        parameter_variance: param_var,
        parameter_share_of_total_pct: param_share_total,
        sobol_total_sum,
        ci,
        parameter_ci,
        parameters: contributions,
        dominant_contributor,
        assumption_count,
        unspecified_source_count,
        n_samples: config.n_samples,
        sampling: config.sampling,
        rho: config.rho,
        warnings,
    })
}

/// Bağımsız girdili doğrusal model (`y = offset + sum_i coeff_i * x_i`) için
/// kapalı-form varyans ve kesin Sobol indeksleri.
#[derive(Debug, Clone, PartialEq)]
pub struct ClosedFormLinearBudget {
    /// Kesin beklenen değer `offset + sum_i coeff_i * nominal_i`.
    pub mean: f64,
    /// Kesin istatistiksel varyans `stat_sigma^2`.
    pub statistical_variance: f64,
    /// Kesin parametre varyansı `sum_i coeff_i^2 * Var(x_i)`.
    pub parameter_variance: f64,
    /// Kesin toplam varyans `statistical_variance + parameter_variance`.
    pub total_variance: f64,
    /// Kesin toplam standart sapma `sqrt(total_variance)`.
    pub total_sigma: f64,
    /// Her girdi için kesin varyans katkısı `coeff_i^2 * Var(x_i)` (girdi sırasıyla).
    pub parameter_variances: Vec<f64>,
    /// Her girdi için kesin Sobol indeksi `Var_i / parameter_variance` (girdi sırasıyla).
    pub sobol_indices: Vec<f64>,
}

/// `y = offset + sum_i coeff[i] * x[i]` doğrusal modeli için kapalı-form varyans
/// ayrışımı hesaplar (analitik doğrulama referansı).
pub fn closed_form_linear_budget(
    offset: f64,
    coefficients: &[f64],
    params: &[InputParameter],
    statistical: &StatisticalUncertainty,
) -> Result<ClosedFormLinearBudget> {
    if !offset.is_finite() {
        return Err(OptError("offset must be finite".into()));
    }
    if coefficients.len() != params.len() {
        return Err(OptError(format!(
            "coefficients length ({}) must match params length ({})",
            coefficients.len(),
            params.len()
        )));
    }
    if !statistical.sigma.is_finite() || statistical.sigma < 0.0 {
        return Err(OptError("statistical sigma must be finite and >= 0".into()));
    }
    let mut mean = offset;
    let mut parameter_variances = Vec::with_capacity(params.len());
    for (&c, p) in coefficients.iter().zip(params.iter()) {
        if !c.is_finite() {
            return Err(OptError("linear coefficients must be finite".into()));
        }
        if !p.nominal.is_finite() {
            return Err(OptError(format!(
                "parameter '{}' nominal value must be finite",
                p.name
            )));
        }
        p.distribution.validate(&p.name)?;
        mean += c * p.nominal;
        parameter_variances.push(c * c * p.variance());
    }
    let statistical_variance = statistical.sigma * statistical.sigma;
    let parameter_variance: f64 = parameter_variances.iter().sum();
    let total_variance = statistical_variance + parameter_variance;
    let sobol_indices = if parameter_variance > 0.0 {
        parameter_variances
            .iter()
            .map(|&v| v / parameter_variance)
            .collect()
    } else {
        vec![0.0; params.len()]
    };
    Ok(ClosedFormLinearBudget {
        mean,
        statistical_variance,
        parameter_variance,
        total_variance,
        total_sigma: total_variance.sqrt(),
        parameter_variances,
        sobol_indices,
    })
}
