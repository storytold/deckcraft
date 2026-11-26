use crate::{Platform, Services, Session, SlideApp};

/// Builds the app on the harness context with in-memory settings.
#[allow(dead_code)] // P3(shell-w11): sh.A11
pub(crate) fn harness(session: Session, services: Services) -> egui_kittest::Harness<'static, SlideApp> {
    let _ = (session, services);
    todo!("sh.A11")
}

/// Builds the app through an adjusted platform and the caller harness builder.
#[allow(dead_code)] // P3(shell-w11): sh.A11
pub(crate) fn harness_with(
    session: Session,
    services: Services,
    builder: egui_kittest::HarnessBuilder<SlideApp>,
    adjust: impl FnOnce(&mut Platform),
) -> egui_kittest::Harness<'static, SlideApp> {
    let _ = (session, services, builder, adjust);
    todo!("sh.A11")
}
