//! Deterministik testler (sabit tohumlar).

use crate::acquisition::{norm_cdf, norm_pdf, ConstrainedEI, Constraint};
use crate::gp::GaussianProcess;
use crate::kernel::{Kernel, Matérn5_2, Rbf};
use crate::lhs::sample_lhs;
use crate::{ExpectedImprovement, ProbabilityOfImprovement, UpperConfidenceBound};

fn assert_approx(a: f64, b: f64) {
    assert!(
        (a - b).abs() < 1e-6 * (1.0 + b.abs()),
        "values differ: {} vs {}",
        a,
        b
    );
}

// --- Matérn 5/2 ---

#[test]
fn matern5_2_kernel_is_valid() {
    // k(x, x) = 1
    let k = Matérn5_2::isotropic(1.0).unwrap();
    assert_approx(k.covariance(&[0.3, -1.0], &[0.3, -1.0]).unwrap(), 1.0);
    // simetri: k(x, x2) = k(x2, x)
    let a = [0.1, 0.2];
    let b = [0.9, -0.4];
    assert_approx(k.covariance(&a, &b).unwrap(), k.covariance(&b, &a).unwrap());
}

#[test]
fn matern5_2_matches_wikipedia_formula() {
    // t = 1 (mesafe 1, l = 1): k = (1 + sqrt(5) + 5/3) * exp(-sqrt(5))
    let k = Matérn5_2::isotropic(1.0).unwrap();
    let x = vec![0.0];
    let x2 = vec![1.0];
    assert_approx(k.distance(&x, &x2).unwrap(), 1.0);
    let c = 5.0f64.sqrt();
    let expected = (1.0 + c + c * c / 3.0) * (-c).exp();
    assert_approx(k.covariance(&x, &x2).unwrap(), expected);
}

#[test]
fn matern5_2_decreases_with_distance() {
    let k = Matérn5_2::isotropic(1.0).unwrap();
    let near = k.covariance(&[0.0], &[0.1]).unwrap();
    let far = k.covariance(&[0.0], &[5.0]).unwrap();
    assert!(near > far);
}

#[test]
fn matern5_2_ard_distance() {
    // ARD: l = [1.0, 5.0]; noktalar [0,0] ve [0,10] -> d = sqrt((10/5)^2) = 2
    let k = Matérn5_2::new(vec![1.0, 5.0]).unwrap();
    let x = vec![0.0, 0.0];
    let x2 = vec![0.0, 10.0];
    assert_approx(k.distance(&x, &x2).unwrap(), 2.0);
}

// --- RBF ---

#[test]
fn rbf_known_value() {
    // isotropik l=1: x=[0], x2=[2] -> k = exp(-d^2/2) = exp(-2)
    let k = Rbf::isotropic(1.0).unwrap();
    assert_approx(k.covariance(&[0.0], &[2.0]).unwrap(), (-2.0f64).exp());
}

#[test]
fn rbf_ard_distance() {
    let k = Rbf::new(vec![1.0, 1.0]).unwrap();
    let x = vec![0.0, 0.0];
    let x2 = vec![0.0, 1.0];
    assert_approx(k.distance(&x, &x2).unwrap(), 1.0);
    assert_approx(k.covariance(&x, &x2).unwrap(), (-0.5f64).exp());
}

// --- doğrulama hataları ---

#[test]
fn kernel_validation_errors() {
    assert!(Matérn5_2::new(vec![]).is_err());
    assert!(Matérn5_2::new(vec![0.0]).is_err());
    assert!(Matérn5_2::new(vec![f64::NAN]).is_err());
    assert!(Matérn5_2::isotropic(f64::NAN).is_err());
    assert!(Matérn5_2::isotropic(-1.0).is_err());
    let k = Matérn5_2::new(vec![1.0, 1.0]).unwrap();
    // boyut uyumsuzluğu -> hata
    assert!(k.covariance(&[0.0], &[0.0, 0.0]).is_err());
}

// --- GP ---

#[test]
fn gp_single_point_predict_and_log_ml() {
    let kernel = Rbf::isotropic(1.0).unwrap();
    let xs = vec![vec![0.0]];
    let ys = vec![0.5];
    let gp = GaussianProcess::new(&xs, &ys, kernel, 0.0).unwrap();
    // n=1, M=[1], alpha = y = 0.5, log ML = -0.5*y*alpha - 0.5*log(2pi)
    // = -0.125 - 0.9189 = -1.04394
    let ml = gp.log_marginal_likelihood();
    assert_approx(ml, -1.0439385);
    // eğitim noktasında medyan = y
    let p = gp.predict(&[0.0]).unwrap();
    assert_approx(p.mean, 0.5);
}

#[test]
fn gp_duplicate_points_need_jitter() {
    let kernel = Rbf::isotropic(1.0).unwrap();
    let xs = vec![vec![0.0], vec![0.0]];
    let ys = vec![0.5, 0.7];
    assert!(GaussianProcess::new(&xs, &ys, kernel.clone(), 0.0).is_err());
    // jitter ile çalışır
    let gp = GaussianProcess::new(&xs, &ys, kernel, 1e-3).unwrap();
    let p = gp.predict(&[0.0]).unwrap();
    // kopyalanan noktalar: ortak medyan ≈ ortalama (0.5 + 0.7) / 2
    assert!((p.mean - 0.6).abs() < 1e-2);
}

#[test]
fn gp_dimension_mismatch_is_error() {
    let kernel = Rbf::isotropic(1.0).unwrap();
    let xs = vec![vec![0.0, 0.0]];
    let ys = vec![0.5];
    assert!(GaussianProcess::new(&xs, &ys, kernel, 0.0).is_err());
}

// --- LHS ---

#[test]
fn lhs_is_deterministic_and_valid() {
    let p1 = sample_lhs(42, 6, 3).unwrap();
    let p2 = sample_lhs(42, 6, 3).unwrap();
    assert_eq!(p1, p2);
    assert_eq!(p1.len(), 6);
    for p in &p1 {
        assert_eq!(p.len(), 3);
        for &v in p {
            assert!((0.0..=1.0).contains(&v));
        }
    }
}

#[test]
fn lhs_rejects_invalid_arguments() {
    assert!(sample_lhs(1, 0, 2).is_err());
    assert!(sample_lhs(1, 2, 0).is_err());
}

// --- kazanım ---

#[test]
fn norm_cdf_and_pdf_values() {
    assert_approx(norm_cdf(0.0), 0.5);
    assert_approx(norm_cdf(1.96), 0.9750021);
    assert_approx(norm_pdf(0.0), 0.39894228);
}

#[test]
fn expected_improvement_values() {
    let ei = ExpectedImprovement::new(0.0, 0.0);
    // mu = f_best, sigma = 1 -> EI = phi(0) * sigma
    assert_approx(ei.evaluate(0.0, 1.0), 0.39894228);
    // mu > f_best (delta = 2.0): EI = 2*Phi(2) + 1*phi(2) > 2.0 (Jensen inequality)
    let ei_pos = ei.evaluate(2.0, 1.0);
    assert_approx(ei_pos, 2.0 * norm_cdf(2.0) + norm_pdf(2.0));
    assert!(ei_pos > 2.0, "EI must exceed mu - f_best when sigma > 0");
    // mu < f_best (delta = -1.0): EI = -1*Phi(-1) + 1*phi(-1) > 0
    let ei_neg = ei.evaluate(-1.0, 1.0);
    assert_approx(ei_neg, -norm_cdf(-1.0) + norm_pdf(-1.0));
    assert!(ei_neg > 0.0, "EI must remain positive for sigma > 0");
    // yalancısız: sigma = 0, mu > f_best -> mu - f_best
    assert_eq!(ei.evaluate(2.0, 0.0), 2.0);
    // yalancısız: sigma = 0, mu <= f_best -> 0
    assert_eq!(ei.evaluate(-1.0, 0.0), 0.0);
}

#[test]
fn upper_confidence_bound_value() {
    let ucb = UpperConfidenceBound::new(2.0);
    assert_eq!(ucb.evaluate(1.0, 0.5), 2.0);
}

#[test]
fn probability_of_improvement_values() {
    let pi = ProbabilityOfImprovement::new(0.0, 0.0);
    assert_approx(pi.evaluate(0.0, 1.0), 0.5);
    // yalancısız: sigma = 0, mu > f_best -> 1
    assert_eq!(pi.evaluate(1.0, 0.0), 1.0);
    assert_eq!(pi.evaluate(-1.0, 0.0), 0.0);
}

struct InRange;
impl Constraint for InRange {
    fn satisfied(&self, x: &[f64]) -> bool {
        x.iter().all(|v| *v >= 0.0 && *v <= 1.0)
    }
}

#[test]
fn constrained_ei_respects_constraint() {
    let c = ConstrainedEI::new(std::rc::Rc::new(InRange), 0.0, 0.0);
    // kısıt sağlanan nokta -> EI değeri
    let inside = c.evaluate(0.0, 1.0, &[0.5]);
    assert_approx(inside, 0.39894228);
    // kısıt sağlanmayan nokta -> -inf
    let outside = c.evaluate(0.0, 1.0, &[1.5]);
    assert_eq!(outside, f64::NEG_INFINITY);
}

// --- GP + LHS entegrasyonu ---

#[test]
fn gp_with_lhs_and_ei() {
    let kernel = Rbf::isotropic(0.5).unwrap();
    let xs = vec![vec![0.2], vec![0.7]];
    let ys = vec![0.0, 0.5];
    let gp = GaussianProcess::new(&xs, &ys, kernel, 1e-6).unwrap();
    let candidates = sample_lhs(11, 6, 1).unwrap();
    let ei = ExpectedImprovement::new(0.5, 0.0);
    for c in &candidates {
        let p = gp.predict(c).unwrap();
        let v = ei.evaluate(p.mean, p.sigma);
        assert!(v.is_finite());
    }
}
