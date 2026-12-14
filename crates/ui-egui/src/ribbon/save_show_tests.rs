//! Record ▸ Export ▸ Save as Show (#1819): save a `.ppsx` copy of the active presentation
//! through the normal Save dialog, with the slide show's main content type.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Read as _;
use std::sync::Arc;

use craft::host::{Picked, ScriptedFiles};
use deckcraft_engine::Session;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use crate::{Services, SlideApp};

/// The Record tab with the host's scripted file service installed.
fn harness(files: Arc<ScriptedFiles>) -> Harness<'static, SlideApp> {
    let mut h = crate::test_harness::harness_with(
        Session::with_new(),
        Services::default(),
        Harness::builder().with_size(egui::vec2(1400.0, 900.0)).with_step_dt(1.0 / 60.0),
        move |platform| platform.host = platform.host.with_files(files),
    );
    h.state_mut().ui.tab = "Record".into();
    h.run_steps(3);
    h
}

/// The main content type declared by the OOXML package in `bytes`.
fn main_content_type(bytes: &[u8]) -> String {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut types = String::new();
    zip.by_name("[Content_Types].xml").unwrap().read_to_string(&mut types).unwrap();
    let at = types.find(r#"PartName="/ppt/presentation.xml""#).unwrap();
    types[at..].split('>').next().unwrap_or_default().to_string()
}

#[test]
fn save_as_show_writes_a_ppsx_with_the_slideshow_content_type() {
    let files = Arc::new(ScriptedFiles::new().saving_suggested());
    let mut h = harness(files.clone());
    let before = h.state().session.active().unwrap().path.clone();

    h.get_by_role_and_label(Role::Button, "Save as Show").click();
    h.run_steps(3);

    let request = files.requests().into_iter().find(|request| request.kind == craft::host::PickKind::Save).expect("the Save dialog opened");
    let name = request.file_name.clone().unwrap_or_default();
    assert!(name.ends_with(".ppsx"), "the Save dialog suggests a show: {name}");
    let path = request.directory.unwrap_or_default().join(&name);
    let bytes = files.file(&path).expect("the show was written through the normal Save path");
    assert!(
        main_content_type(&bytes).contains("application/vnd.openxmlformats-officedocument.presentationml.slideshow.main+xml"),
        "a .ppsx declares the slide show's main part"
    );
    let status = h.state().status.as_ref().map(|(m, _)| m.clone()).unwrap_or_default();
    assert!(status.contains("Saved") && status.contains(".ppsx"), "the status bar names the copy: {status}");
    assert_eq!(h.state().session.active().unwrap().path, before, "a show is a copy: the presentation keeps its own file");
}

#[test]
fn save_as_show_reports_a_failed_save_in_the_status_bar() {
    let files = Arc::new(ScriptedFiles::answering([Picked::Failed("disk full".into())]));
    let mut h = harness(files);

    h.get_by_role_and_label(Role::Button, "Save as Show").click();
    h.run_steps(3);

    let status = h.state().status.as_ref().map(|(m, _)| m.clone()).unwrap_or_default();
    assert!(status.contains("disk full"), "the failure is shown: {status}");
}
