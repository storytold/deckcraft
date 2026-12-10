//! Set the immutable nightly Windows identity before any native window or COM service.
//! Stable deliberately leaves its implicit shortcut/path identity unchanged.

use std::sync::OnceLock;

#[derive(Clone, Debug, thiserror::Error)]
pub enum IdentityError {
    #[error("{0}")]
    Configuration(String),
}

pub fn initialize(nightly: bool, app_id: &str) -> Result<(), IdentityError> {
    configure(nightly && cfg!(windows), app_id, |id| {
        static RESULT: OnceLock<Result<(), String>> = OnceLock::new();
        RESULT
            .get_or_init(|| {
                #[cfg(windows)]
                {
                    winsafe::SetCurrentProcessExplicitAppUserModelID(id)
                        .map_err(|error| format!("cannot set the nightly Windows identity: {error}"))?;
                    let actual = winsafe::GetCurrentProcessExplicitAppUserModelID()
                        .map_err(|error| format!("cannot read back the nightly Windows identity: {error}"))?;
                    if actual != id {
                        return Err("the native Windows identity did not match the selected nightly channel".into());
                    }
                    Ok(())
                }
                #[cfg(not(windows))]
                {
                    let _ = id;
                    Ok(())
                }
            })
            .clone()
    })
    .map_err(IdentityError::Configuration)
}

fn configure(explicit_nightly: bool, app_id: &str, set: impl FnOnce(&str) -> Result<(), String>) -> Result<(), String> {
    if explicit_nightly { set(app_id) } else { Ok(()) }
}
