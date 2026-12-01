//! End-to-end: solve small designs and check every state both at codeword level and with a real decoder.

use qrdial::{Options, Shape, SvgStyle};

fn check(shape: Shape, msgs: &[&str], rots: Option<Vec<usize>>) {
    let o = Options { msgs: msgs.iter().map(|s| s.to_string()).collect(), rots, shape, ..Options::default() };
    let s = qrdial::solve(&o, &mut |_| {}).expect("solvable");
    for (k, r) in s.self_check() { r.unwrap_or_else(|e| panic!("state {k}: {e}")); }
    for (i, &k) in s.rots.iter().enumerate() {
        let got = qrdial::decode(&s.render(k as f64 * 90.0, 8, s.seam.default_gap_shade(), true, true));
        assert!(got.contains(&s.msgs[i]), "state {k}: decoded {got:?}, want {:?}", s.msgs[i]);
    }
    for ring in [true, false] {
        for style in [SvgStyle::Engrave, SvgStyle::Preview] {
            let svg = s.svg(ring, 0.4, style);
            assert!(svg.starts_with("<svg") && svg.trim_end().ends_with("</svg>"));
        }
    }
}

#[test]
fn plug_four_states() {
    check(Shape::Plug, &["HTTPS://X.CO/A", "HTTPS://X.CO/B", "HTTPS://X.CO/C", "HTTPS://X.CO/D"], None);
}

#[test]
fn circle_two_states() {
    check(Shape::Circle, &["HELLO", "WORLD"], Some(vec![0, 1]));
}

/// v11 with a dark seam is a valid code but rqrr misreads its grid size once rendered; the solver must skip it.
#[test]
fn circle_four_states_mixed_lengths() {
    check(Shape::Circle, &["HTTPS://X.CO/A", "HTTPS://X.CO/BB", "HTTPS://X.CO/C", "HTTPS://X.CO/D"], None);
}

#[test]
fn rejects_bad_input() {
    let o = Options { msgs: vec!["A".into(), "B".into()], rots: Some(vec![1, 1]), ..Options::default() };
    assert!(qrdial::solve(&o, &mut |_| {}).is_err());
    let o = Options { msgs: vec![], ..Options::default() };
    assert!(qrdial::solve(&o, &mut |_| {}).is_err());
}
