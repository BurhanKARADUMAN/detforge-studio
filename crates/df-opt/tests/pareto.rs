//! Kapsayıcı testler: Pareto cephesi (CTR vs enerji çözünürlüğü vs maliyet/ağırlık).

use df_opt::{dominates, pareto_front};

#[test]
fn dominates_requires_all_less_and_one_strict() {
    // minimize: hedef düşük değerde iyi
    assert!(dominates(&[1.0, 2.0], &[2.0, 3.0]));
    // tam eşit dominate etmez
    assert!(!dominates(&[1.0, 2.0], &[1.0, 2.0]));
    // irrendik (bir koordinatta daha iyi, birinde daha kötü)
    assert!(!dominates(&[1.0, 5.0], &[2.0, 3.0]));
}

#[test]
fn pareto_front_extracts_nondominated_and_counts_dominated() {
    // minimize: [ctr, çözünürlük, maliyet/ağırlık]
    let cands = vec![
        vec![0.70, 0.50, 1.0],
        vec![0.80, 0.40, 2.0],
        vec![0.65, 0.60, 1.5],
        vec![0.75, 0.55, 1.3], // [0.70, 0.50, 1.0] ile domine ediliyor
    ];
    let front = pareto_front(&cands).unwrap();
    assert_eq!(front.points.len(), 3);
    assert_eq!(front.dominated, 1);
    assert_eq!(front.points[0], vec![0.70, 0.50, 1.0]);
    assert_eq!(front.points[1], vec![0.80, 0.40, 2.0]);
    assert_eq!(front.points[2], vec![0.65, 0.60, 1.5]);
}

#[test]
fn pareto_front_is_nondominated_semantics() {
    let cands = vec![
        vec![0.70, 0.50, 1.0],
        vec![0.80, 0.40, 2.0],
        vec![0.75, 0.55, 1.3],
    ];
    let front = pareto_front(&cands).unwrap();
    assert!(front.is_nondominated(&[0.70, 0.50, 1.0]));
    // cephe dışı bir aday hiçbir cephe noktasını dominate etmiyor
    assert!(!front.is_nondominated(&[0.75, 0.55, 1.3]));
}

#[test]
fn pareto_front_rejects_invalid_input() {
    assert!(pareto_front(&[]).is_err());
    assert!(pareto_front(&[vec![]]).is_err());
    assert!(pareto_front(&[vec![f64::NAN]]).is_err());
    assert!(pareto_front(&[vec![0.0, 1.0], vec![0.0]]).is_err());
}

#[test]
fn pareto_front_all_equal_is_empty_front() {
    // Tüm adaylar birbirini dominate edemez (tam eşit dominate etmez)
    let cands = vec![vec![1.0, 2.0], vec![1.0, 2.0]];
    let front = pareto_front(&cands).unwrap();
    assert_eq!(front.points.len(), 2);
    assert_eq!(front.dominated, 0);
}
