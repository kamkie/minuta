use super::Meeting;
use gpui_kit::{AppContext, TestAppContext, base::Root, px, size, test::TestWindowExt};

#[gpui_kit::test]
fn replay_controls(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let mut meeting = None;
    let handle = cx.open_window(size(px(1100.), px(820.)), |window, cx| {
        let view = cx.new(|cx| Meeting::new(window, cx, true, 0));
        meeting = Some(view.clone());
        Root::new(view, window, cx)
    });
    let view = meeting.unwrap();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("pause", cx);
        assert!(view.read(cx).paused);
        view.update(cx, |v, cx| v.advance(cx));
        assert_eq!(view.read(cx).tick, 0);
        window.click("pause", cx);
        window.click(("theme", 1usize), cx);
        assert!(view.read(cx).light);
        window.click("notes", cx);
        assert!(!view.read(cx).show_notes);
        window.click("notes", cx);
        window.click(("pin", 0usize), cx);
        window.click(("dismiss", 1usize), cx);
        assert!(!view.read(cx).shown[1]);
        window.click("suggest", cx);
        assert!(view.read(cx).shown[1]);
        window.click("why", cx);
        assert!(view.read(cx).why);
        assert!(view.read(cx).pinned[0]);
        view.update(cx, |v, cx| {
            for _ in 0..400 {
                v.advance(cx)
            }
        });
        assert_eq!(view.read(cx).shown, [true, false, false]);
        assert_eq!(view.read(cx).list.item_count(), 18);
        window.render_frame(cx);
        window.click(("pin", 0usize), cx);
        assert!(!view.read(cx).pinned[0]);
        view.update(cx, |v, cx| {
            for _ in 0..399 {
                v.advance(cx);
            }
        });
        assert!(view.read(cx).shown[0]);
        view.update(cx, |v, cx| v.advance(cx));
        assert!(!view.read(cx).shown[0]);
        window.render_frame(cx);
        window.click("collapse", cx);
        assert!(view.read(cx).collapsed);
        assert!(window.try_find("splitter").is_none());
        window.click("refresh", cx);
        assert!(!view.read(cx).collapsed);
        window.click("qa", cx);
        window.click("question", cx);
        window.input("What changed?", cx);
        window.click("ask", cx);
        assert_eq!(view.read(cx).answer.as_ref().unwrap().0, "What changed?");
        window.click("hints", cx);
        assert!(view.read(cx).show_hints && !view.read(cx).asking);
        window.click("qa", cx);
        window.click("notes", cx);
        assert!(view.read(cx).show_notes && !view.read(cx).asking);
        window.click("stop", cx);
        assert!(view.read(cx).stopped);
        assert_eq!(view.read(cx).list.item_count(), 8);
        window.click("pause", cx);
        assert!(!view.read(cx).stopped);
    })
    .unwrap();
}
