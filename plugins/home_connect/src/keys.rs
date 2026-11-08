//! Home Connect setting, status, program and enum keys, and how Lar names them.
//!
//! Key spellings come from <https://api-docs.home-connect.com/settings/>,
//! <https://api-docs.home-connect.com/states/> and <https://api-docs.home-connect.com/programs-and-options/>.
//! The snake-case names match what Home Assistant's Home Connect integration shows, so the
//! automations Jim already has keep their option names.

/// Setting key for power.
pub(crate) const POWER_STATE: &str = "BSH.Common.Setting.PowerState";
/// Enum value for power on.
pub(crate) const POWER_ON: &str = "BSH.Common.EnumType.PowerState.On";
/// Enum value for power off.
pub(crate) const POWER_OFF: &str = "BSH.Common.EnumType.PowerState.Off";
/// Enum value for standby (some models report this instead of off).
pub(crate) const POWER_STANDBY: &str = "BSH.Common.EnumType.PowerState.Standby";
/// Status key for the door.
pub(crate) const DOOR_STATE: &str = "BSH.Common.Status.DoorState";
/// Status key for the operation state.
pub(crate) const OPERATION_STATE: &str = "BSH.Common.Status.OperationState";
/// Status key: whether remote start is currently allowed.
pub(crate) const REMOTE_START_ALLOWED: &str = "BSH.Common.Status.RemoteControlStartAllowed";
/// Status key: whether remote control is active.
#[allow(dead_code)] // a documented key the entity table doesn't use
pub(crate) const REMOTE_CONTROL_ACTIVE: &str = "BSH.Common.Status.RemoteControlActive";
/// Event key when the active program changes.
pub(crate) const ACTIVE_PROGRAM: &str = "BSH.Common.Root.ActiveProgram";
/// Event key when the selected program changes.
#[allow(dead_code)] // a documented key the entity table doesn't use
pub(crate) const SELECTED_PROGRAM: &str = "BSH.Common.Root.SelectedProgram";
/// Command key to resume a paused program.
pub(crate) const RESUME_COMMAND: &str = "BSH.Common.Command.ResumeProgram";

/// Snake-cases one dotless word: an underscore goes between a lowercase letter or digit and a
/// following uppercase letter, and between a letter and a following digit.
fn snake_into(out: &mut String, word: &str) {
    let mut prev: Option<char> = None;
    for c in word.chars() {
        if let Some(p) = prev {
            let upper_after_lower = c.is_uppercase() && (p.is_lowercase() || p.is_ascii_digit());
            let digit_after_letter = c.is_ascii_digit() && p.is_alphabetic();
            if upper_after_lower || digit_after_letter {
                out.push('_');
            }
        }
        out.extend(c.to_lowercase());
        prev = Some(c);
    }
}

/// The option name for a program key: `Dishcare.Dishwasher.Program.Auto2` becomes
/// `dishcare_dishwasher_program_auto_2`.
pub(crate) fn program_option(key: &str) -> String {
    let mut out = String::with_capacity(key.len() + 8);
    for (i, part) in key.split('.').enumerate() {
        if i > 0 {
            out.push('_');
        }
        snake_into(&mut out, part);
    }
    out
}

/// The state name for an enum value: the last dotted segment in snake case, so
/// `BSH.Common.EnumType.OperationState.DelayedStart` becomes `delayed_start`.
pub(crate) fn enum_value(value: &str) -> String {
    let last = value.rsplit('.').next().unwrap_or(value);
    let mut out = String::with_capacity(last.len() + 4);
    snake_into(&mut out, last);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_options() {
        for (key, want) in [
            (
                "Dishcare.Dishwasher.Program.Auto2",
                "dishcare_dishwasher_program_auto_2",
            ),
            (
                "Dishcare.Dishwasher.Program.Eco50",
                "dishcare_dishwasher_program_eco_50",
            ),
            (
                "Dishcare.Dishwasher.Program.PreRinse",
                "dishcare_dishwasher_program_pre_rinse",
            ),
            (
                "Dishcare.Dishwasher.Program.Quick45",
                "dishcare_dishwasher_program_quick_45",
            ),
            (
                "Dishcare.Dishwasher.Program.NightWash",
                "dishcare_dishwasher_program_night_wash",
            ),
            ("Eco50", "eco_50"),
            ("PreRinse", "pre_rinse"),
            ("", ""),
        ] {
            assert_eq!(program_option(key), want, "{key}");
        }
    }

    #[test]
    fn enum_values() {
        for (value, want) in [
            (
                "BSH.Common.EnumType.OperationState.DelayedStart",
                "delayed_start",
            ),
            ("BSH.Common.EnumType.OperationState.Run", "run"),
            ("BSH.Common.EnumType.DoorState.Open", "open"),
            ("BSH.Common.EnumType.PowerState.On", "on"),
            ("Eco50", "eco_50"),
            ("Pause", "pause"),
            ("", ""),
        ] {
            assert_eq!(enum_value(value), want, "{value}");
        }
    }
}
