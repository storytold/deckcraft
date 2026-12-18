use super::{SnapshotDelta, merge, snapshot};

#[test]
fn omitted_previews_keep_their_allocations_across_mixed_updates() {
    let mut previous = snapshot();
    previous.slides = Some(vec![previous.current.clone().unwrap()]);
    let current = previous.current.as_ref().unwrap().rgba.as_ptr();
    let next = previous.next.as_ref().unwrap().rgba.as_ptr();
    let slides = previous.slides.as_ref().unwrap().as_ptr();
    let slide_pixels = previous.slides.as_ref().unwrap()[0].rgba.as_ptr();

    let mut incoming = snapshot();
    incoming.current = None;
    incoming.next = None;
    incoming.slides = None;
    incoming.slide += 1;
    let delta = SnapshotDelta { snapshot: incoming.clone(), current_changed: false, next_changed: false, seq: 1 };
    let retained = merge(Some(previous), delta);
    assert_eq!(retained.current.as_ref().unwrap().rgba.as_ptr(), current);
    assert_eq!(retained.next.as_ref().unwrap().rgba.as_ptr(), next);
    assert_eq!(retained.slides.as_ref().unwrap().as_ptr(), slides);
    assert_eq!(retained.slides.as_ref().unwrap()[0].rgba.as_ptr(), slide_pixels);
    assert_eq!(retained.slide, incoming.slide);

    incoming.next = snapshot().next;
    incoming.slides = Some(Vec::new());
    let delta = SnapshotDelta { snapshot: incoming.clone(), current_changed: false, next_changed: true, seq: 2 };
    let mixed = merge(Some(retained), delta);
    assert_eq!(mixed.current.as_ref().unwrap().rgba.as_ptr(), current);
    assert_eq!(mixed.next, incoming.next);
    assert!(mixed.slides.as_ref().unwrap().is_empty());

    incoming.next = None;
    let delta = SnapshotDelta { snapshot: incoming.clone(), current_changed: true, next_changed: true, seq: 3 };
    let cleared = merge(Some(mixed), delta);
    assert!(cleared.current.is_none() && cleared.next.is_none());
    let delta = SnapshotDelta { snapshot: snapshot(), current_changed: false, next_changed: false, seq: 0 };
    let first = merge(None, delta);
    assert!(first.current.is_some() && first.next.is_some());
}
