//! One rule for Windows' firewall: other devices may send to this one program, by UDP.

use std::path::Path;
use windows::Win32::Foundation::{VARIANT_FALSE, VARIANT_TRUE};
use windows::Win32::NetworkManagement::WindowsFirewall::*;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::core::{BSTR, Result};

const NAME: &str = "Tether (incoming)";
const UDP: i32 = 17;

fn policy() -> Result<INetFwPolicy2> {
    // SAFETY: standard COM creation. If COM is there already, all the better.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER)
    }
}

/// The kinds of network where the rule applies.
fn profiles(public: bool) -> i32 {
    let private = NET_FW_PROFILE2_PRIVATE.0 | NET_FW_PROFILE2_DOMAIN.0;
    if public {
        private | NET_FW_PROFILE2_PUBLIC.0
    } else {
        private
    }
}

/// Whether this machine is on a network now that Windows calls public. Any user may ask.
pub fn is_public_now() -> bool {
    // SAFETY: plain COM calls on a live object.
    policy()
        .and_then(|policy| unsafe { policy.CurrentProfileTypes() })
        .is_ok_and(|now| now & NET_FW_PROFILE2_PUBLIC.0 != 0)
}

fn rule(program: &Path, profiles: i32) -> Result<INetFwRule> {
    // SAFETY: standard COM creation and calls on a live object.
    unsafe {
        let rule: INetFwRule = CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER)?;
        rule.SetName(&BSTR::from(NAME))?;
        rule.SetDescription(&BSTR::from(
            "Lets other devices reach Tether. Only paired ones get in.",
        ))?;
        rule.SetApplicationName(&BSTR::from(program.display().to_string()))?;
        rule.SetProtocol(UDP)?;
        rule.SetDirection(NET_FW_RULE_DIR_IN)?;
        rule.SetAction(NET_FW_ACTION_ALLOW)?;
        rule.SetProfiles(profiles)?;
        // Nothing from the internet that a router lets through on its own.
        rule.SetEdgeTraversal(VARIANT_FALSE)?;
        rule.SetEnabled(VARIANT_TRUE)?;
        Ok(rule)
    }
}

/// Replaces our rule. Returns the kinds of network of the one before.
fn replace(new: Option<(&Path, i32)>) -> Result<Option<i32>> {
    // SAFETY: plain COM calls on live objects.
    unsafe {
        let rules = policy()?.Rules()?;
        let name = BSTR::from(NAME);
        let mut before = None;
        while let Ok(old) = rules.Item(&name) {
            before = Some(old.Profiles()?);
            rules.Remove(&name)?;
        }
        if let Some((program, profiles)) = new {
            rules.Add(&rule(program, profiles)?)?;
        }
        Ok(before)
    }
}

pub fn allow(program: &Path, public: bool) -> Result<Option<i32>> {
    replace(Some((program, profiles(public))))
}

pub fn remove() -> Result<()> {
    replace(None).map(|_| ())
}

/// Brings back what [`allow`] returned.
pub fn restore(program: &Path, before: Option<i32>) -> Result<()> {
    replace(before.map(|profiles| (program, profiles))).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rule only exists in memory. Nothing adds it to the firewall here.
    #[test]
    fn the_rule_is_as_narrow_as_it_should_be() {
        let _ = policy();
        let program = Path::new(r"C:\Program Files\Tether\tether.exe");
        for (public, expected) in [(false, 1 | 2), (true, 1 | 2 | 4)] {
            let rule = rule(program, profiles(public)).unwrap();
            // SAFETY: plain COM calls on a live object.
            unsafe {
                assert_eq!(rule.Profiles().unwrap(), expected);
                assert_eq!(rule.Protocol().unwrap(), UDP);
                assert_eq!(rule.Direction().unwrap(), NET_FW_RULE_DIR_IN);
                assert_eq!(
                    String::from_utf16_lossy(&rule.ApplicationName().unwrap()),
                    program.display().to_string()
                );
                assert_eq!(rule.EdgeTraversal().unwrap(), VARIANT_FALSE);
            }
        }
    }
}
