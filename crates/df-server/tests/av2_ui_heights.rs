//! AV.2 (C): the 17 plots the hunter found too low on a 1920x1000 screen get a screen-relative
//! default height (>= 300 px) and the enlarge button's full-window rule stays in force.

use std::path::PathBuf;

const IDS: [&str; 17] = [
    "canvasDeadTime",
    "canvasCoincGeo",
    "canvasSemiCce",
    "canvasSemiMca",
    "canvasUcmpOverlay",
    "canvasUcmpResid",
    "canvasLabScan",
    "canvasHwCompare",
    "canvasHwResid",
    "canvasHwWave",
    "canvasHwLive",
    "canvasDaqEnergyHist",
    "canvasDaqTimeHist",
    "canvasRadDcr",
    "canvasRadLce",
    "canvasRadRes",
    "canvasRadCtr",
];

fn read(rel: &str) -> String {
    std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(rel),
    )
    .unwrap()
}

#[test]
fn tall_plots_use_screen_relative_height_not_a_fixed_small_one() {
    let html = read("ui/index.html");
    for id in IDS {
        let start = html
            .find(&format!("<canvas id=\"{id}\""))
            .unwrap_or_else(|| panic!("{id}"));
        let tag = &html[start..start + html[start..].find('>').unwrap()];
        assert!(
            tag.contains("df-tall"),
            "{id}: missing df-tall class: {tag}"
        );
        assert!(
            !tag.contains("height"),
            "{id}: fixed inline height would beat the class: {tag}"
        );
    }
}

#[test]
fn df_tall_rule_is_clamped_to_at_least_300px_and_scales_with_the_screen() {
    let css = read("ui/styles.css");
    let at = css.find(".main-canvas.df-tall").expect("rule");
    let rule = &css[at..at + css[at..].find('}').unwrap()];
    assert!(rule.contains("clamp(300px,"), "{rule}");
    // 1366x768: 36vh = 276 px -> clamped to 300 px (page scrolls; nothing overflows sideways).
    // 1920x1000: 36vh = 360 px.
    assert!(rule.contains("36vh"), "{rule}");
    // Enlarged panel keeps its own !important full-window height, so the button still works.
    assert!(
        css.contains(".plot-box.df-max canvas"),
        "enlarge rule missing"
    );
}
