use super::{Mode, Status};
use anyhow::{Context, Result, bail, ensure};
use windows::{
    ApplicationModel::{
        Activation::ActivationKind, AppInstance, StartupTask, StartupTaskState as State,
    },
    Win32::{
        System::WinRT::{
            RO_INIT_MULTITHREADED, RO_INIT_SINGLETHREADED, RO_INIT_TYPE, RoInitialize,
            RoUninitialize,
        },
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    },
    core::{HSTRING, PCWSTR, w},
};

const TASK_ID: &str = "TomorrowStartup";

pub fn open_settings() -> Result<()> {
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            w!("ms-settings:startupapps"),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    ensure!(
        result.0 as isize > 32,
        "Open Windows Settings > Apps > Startup."
    );
    Ok(())
}

fn with_runtime<T>(model: RO_INIT_TYPE, run: impl FnOnce() -> Result<T>) -> Result<T> {
    unsafe { RoInitialize(model)? };
    let result = run();
    unsafe { RoUninitialize() };
    result
}

pub(super) fn startup_activation() -> bool {
    // Older Windows versions can ignore the manifest's uap10:Parameters.
    with_runtime(RO_INIT_SINGLETHREADED, || {
        Ok(AppInstance::GetActivatedEventArgs()?.Kind()? == ActivationKind::StartupTask)
    })
    .unwrap_or(false)
}

fn with_task<T>(run: impl FnOnce(&StartupTask) -> Result<T>) -> Result<T> {
    with_runtime(RO_INIT_MULTITHREADED, || {
        let task = StartupTask::GetAsync(&HSTRING::from(TASK_ID))
            .and_then(|operation| operation.get())
            .context("Windows startup task unavailable")?;
        run(&task)
    })
}

fn status_for(state: State) -> Result<Status> {
    match state {
        State::Disabled => Ok(Status::Editable(Mode::Packaged, false)),
        State::Enabled => Ok(Status::Editable(Mode::Packaged, true)),
        State::DisabledByUser => Ok(Status::DisabledByUser),
        State::DisabledByPolicy => Ok(Status::ByPolicy(false)),
        State::EnabledByPolicy => Ok(Status::ByPolicy(true)),
        _ => bail!("Unrecognized Windows startup state: {}", state.0),
    }
}

pub(super) fn status() -> Result<Status> {
    with_task(|task| status_for(task.State()?))
}

fn change(state: State, enabled: bool, apply: impl FnOnce() -> Result<State>) -> Result<()> {
    match status_for(state)? {
        Status::DisabledByUser => bail!("Re-enable Tomorrow in Windows Settings > Apps > Startup."),
        Status::ByPolicy(_) => bail!("Windows policy controls startup."),
        Status::Editable(_, on) if on == enabled => return Ok(()),
        Status::Editable(..) => {}
    }
    ensure!(
        status_for(apply()?)? == Status::Editable(Mode::Packaged, enabled),
        "Windows did not apply the requested startup change. Check Settings > Apps > Startup."
    );
    Ok(())
}

pub(super) fn set(enabled: bool) -> Result<()> {
    with_task(|task| {
        change(task.State()?, enabled, || {
            if enabled {
                let result = task.RequestEnableAsync()?.get()?;
                if result != State::Enabled {
                    return Ok(result);
                }
            } else {
                task.Disable()?;
            }
            Ok(task.State()?)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_restrictions_are_read_only_even_if_the_dialog_is_stale() -> Result<()> {
        assert_eq!(status_for(State::DisabledByUser)?, Status::DisabledByUser);
        assert_eq!(status_for(State::EnabledByPolicy)?, Status::ByPolicy(true));
        assert_eq!(
            status_for(State::DisabledByPolicy)?,
            Status::ByPolicy(false)
        );
        for state in [
            State::DisabledByUser,
            State::EnabledByPolicy,
            State::DisabledByPolicy,
            State(-1),
        ] {
            for enabled in [true, false] {
                assert!(change(state, enabled, || panic!("unexpected change")).is_err());
            }
        }
        Ok(())
    }

    #[test]
    fn requests_must_reach_the_confirmed_state() -> Result<()> {
        change(State::Enabled, true, || panic!("already on"))?;
        change(State::Disabled, false, || panic!("already off"))?;
        change(State::Disabled, true, || Ok(State::Enabled))?;
        change(State::Enabled, false, || Ok(State::Disabled))?;
        assert!(change(State::Disabled, true, || Ok(State::DisabledByUser)).is_err());
        assert!(change(State::Enabled, false, || Ok(State::Enabled)).is_err());
        Ok(())
    }
}
