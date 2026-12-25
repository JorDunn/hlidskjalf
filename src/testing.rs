//! Helpers shared by the tests: drawing a widget without a window.

/// Draw `element` at `size` without a window and return its RGBA pixels.
pub fn pixels<'a, Message: 'a>(
    size: iced::Size,
    element: impl Into<iced::Element<'a, Message>>,
) -> Vec<u8> {
    let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), size, element);
    snapshot_pixels(&mut ui)
}

/// The RGBA pixels of what `ui` shows now.
pub fn snapshot_pixels<Message>(ui: &mut iced_test::Simulator<'_, Message>) -> Vec<u8> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    // Tests run at the same time in one process, so each picture gets a
    // folder of its own.
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let directory = std::env::temp_dir().join(format!(
        "hlidskjalf-picture-{}-{number}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&directory);

    // `matches_image` writes the file when it is missing, which is the one
    // way to get at a snapshot's pixels.
    let snapshot = ui.snapshot(&iced::Theme::Dark).expect("the widget draws");
    assert!(snapshot
        .matches_image(directory.join("widget"))
        .expect("the snapshot saves"));
    let written = std::fs::read_dir(&directory)
        .expect("the snapshot directory exists")
        .next()
        .expect("one file was written")
        .expect("the entry reads")
        .path();
    let file = std::io::BufReader::new(std::fs::File::open(written).expect("it opens"));
    let mut reader = png::Decoder::new(file).read_info().expect("a PNG");
    let mut bytes = vec![0; reader.output_buffer_size().expect("it fits in memory")];
    reader.next_frame(&mut bytes).expect("one frame");
    let _ = std::fs::remove_dir_all(&directory);
    bytes
}
