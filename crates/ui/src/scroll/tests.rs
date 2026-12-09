use super::*;

const LINE: f32 = 22.;

fn scroller() -> SmoothScroll {
    let mut s = SmoothScroll::new(LINE);
    s.set_max(1000. * LINE);
    s
}

/// Ticks at 120 Hz until the view rests; returns the frames it took.
fn run(s: &mut SmoothScroll, now: &mut Instant) -> usize {
    let mut frames = 0;
    loop {
        *now += Duration::from_micros(8333);
        frames += 1;
        if !s.tick(*now) {
            return frames;
        }
        assert!(frames < 1000, "never settled");
    }
}

#[test]
fn wheel_notch_glides_to_three_lines() {
    let mut s = scroller();
    let mut now = Instant::now();
    s.scroll_by(3. * LINE, false, now);
    now += Duration::from_millis(8);
    s.tick(now);
    assert!(s.offset() > 0. && s.offset() < 3. * LINE, "moves part way per frame");
    let frames = run(&mut s, &mut now);
    assert_eq!(s.offset(), 3. * LINE);
    assert!(frames < 60, "settles within half a second, took {frames}");
}

#[test]
fn slow_drag_snaps_to_lines() {
    let mut s = scroller();
    let mut now = Instant::now();
    // 1.5 px per 120 Hz frame = 180 px/s, about 8 lines/s: slow.
    for _ in 0..10 {
        now += Duration::from_micros(8333);
        s.scroll_by(1.5, true, now);
        assert_eq!(s.target % LINE, 0., "slow input targets whole lines");
    }
}

#[test]
fn fast_swipe_is_free_then_settles_on_a_line() {
    let mut s = scroller();
    let mut now = Instant::now();
    for _ in 0..20 {
        now += Duration::from_micros(8333);
        s.scroll_by(37., true, now);
        s.tick(now);
    }
    assert_ne!(s.target % LINE, 0., "fast input follows the fingers");
    s.settle();
    run(&mut s, &mut now);
    assert_eq!(s.offset() % LINE, 0.);
    assert_eq!(s.offset(), (740. / LINE).round() * LINE);
}

#[test]
fn quiet_input_settles_on_its_own() {
    let mut s = scroller();
    let mut now = Instant::now();
    for _ in 0..20 {
        now += Duration::from_micros(8333);
        s.scroll_by(37., true, now);
        s.tick(now);
    }
    run(&mut s, &mut now);
    assert_eq!(s.offset() % LINE, 0., "lands on a line without settle()");
}

#[test]
fn clamped_to_bounds() {
    let mut s = scroller();
    let mut now = Instant::now();
    s.scroll_by(-100., false, now);
    run(&mut s, &mut now);
    assert_eq!(s.offset(), 0.);
    s.scroll_by(1e9, false, now);
    run(&mut s, &mut now);
    assert_eq!(s.offset(), 1000. * LINE);
}

#[test]
fn free_scroller_rests_where_input_left_it() {
    let mut s = SmoothScroll::free(LINE);
    s.set_max(1000.);
    let mut now = Instant::now();
    // Slow input: a line scroller would step by lines.
    for _ in 0..10 {
        now += Duration::from_micros(8333);
        s.scroll_by(1.5, true, now);
    }
    s.settle();
    run(&mut s, &mut now);
    assert_eq!(s.offset(), 15.);
}

#[test]
fn reveal_range_moves_the_least() {
    let mut s = SmoothScroll::free(LINE);
    s.set_max(1000.);
    let mut now = Instant::now();
    // Already in view: stays.
    s.reveal_range(10., 50., 200., now);
    run(&mut s, &mut now);
    assert_eq!(s.offset(), 0.);
    // Past the end: its end lands on the view's end.
    s.reveal_range(300., 340., 200., now);
    run(&mut s, &mut now);
    assert_eq!(s.offset(), 140.);
    // Before the start: its start lands on the view's start.
    s.reveal_range(100., 140., 200., now);
    run(&mut s, &mut now);
    assert_eq!(s.offset(), 100.);
    // Clamped to what can scroll.
    s.reveal_range(5000., 5040., 200., now);
    run(&mut s, &mut now);
    assert_eq!(s.offset(), 1000.);
}

#[test]
fn long_frame_does_not_jump() {
    let mut s = scroller();
    let now = Instant::now();
    s.scroll_by(30. * LINE, false, now);
    s.tick(now + Duration::from_secs(2));
    assert!(s.offset() < 30. * LINE, "a stalled frame still eases");
}
