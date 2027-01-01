//! Two rules for Windows' firewall: other devices may send to this one program by UDP, and browsers may
//! reach its page, if the user has turned that on once.

use std::path::Path;
use windows::Win32::Foundation::{VARIANT_FALSE, VARIANT_TRUE};
use windows::Win32::NetworkManagement::WindowsFirewall::*;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::core::{BSTR, Result};

struct Kind {
    name: &'static str,
    description: &'static str,
    protocol: i32,
    /// `None` for all.
    port: Option<u16>,
}

const DEVICES: Kind = Kind {
    name: "Tether (incoming)",
    description: "Lets other devices reach Tether. Only paired ones get in.",
    protocol: 17, // UDP
    port: None,
};
const BROWSERS: Kind = Kind {
    name: "Tether in a browser (incoming)",
    description: "Lets web browsers reach Tether's page. Only paired ones see more than that.",
    protocol: 6, // TCP
    port: Some(web::PORT),
};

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

fn rule(kind: &Kind, program: &Path, profiles: i32) -> Result<INetFwRule> {
    // SAFETY: standard COM creation and calls on a live object.
    unsafe {
        let rule: INetFwRule = CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER)?;
        rule.SetName(&BSTR::from(kind.name))?;
        rule.SetDescription(&BSTR::from(kind.description))?;
        rule.SetApplicationName(&BSTR::from(program.display().to_string()))?;
        rule.SetProtocol(kind.protocol)?;
        if let Some(port) = kind.port {
            rule.SetLocalPorts(&BSTR::from(port.to_string()))?;
        }
        rule.SetDirection(NET_FW_RULE_DIR_IN)?;
        rule.SetAction(NET_FW_ACTION_ALLOW)?;
        rule.SetProfiles(profiles)?;
        // Nothing from the internet that a router lets through on its own.
        rule.SetEdgeTraversal(VARIANT_FALSE)?;
        rule.SetEnabled(VARIANT_TRUE)?;
        Ok(rule)
    }
}

/// Replaces one of our rules. Returns the kinds of network of the one before.
fn replace(kind: &Kind, new: Option<(&Path, i32)>) -> Result<Option<i32>> {
    // SAFETY: plain COM calls on live objects.
    unsafe {
        let rules = policy()?.Rules()?;
        let name = BSTR::from(kind.name);
        let mut before = None;
        while let Ok(old) = rules.Item(&name) {
            before = Some(old.Profiles()?);
            rules.Remove(&name)?;
        }
        if let Some((program, profiles)) = new {
            rules.Add(&rule(kind, program, profiles)?)?;
        }
        Ok(before)
    }
}

pub fn allow(program: &Path, public: bool) -> Result<Option<i32>> {
    replace(&DEVICES, Some((program, profiles(public))))
}

pub fn remove() -> Result<()> {
    replace(&BROWSERS, None)?;
    replace(&DEVICES, None).map(|_| ())
}

fn find(kind: &Kind) -> Result<INetFwRule> {
    // SAFETY: plain COM calls on live objects.
    unsafe { policy()?.Rules()?.Item(&BSTR::from(kind.name)) }
}

/// Whether browsers can reach this program. Any user may ask.
pub fn lets_browsers_in(program: &Path) -> bool {
    // SAFETY: a plain COM call on a live object.
    let other = find(&BROWSERS).and_then(|rule| unsafe { rule.ApplicationName() });
    other.is_ok_and(|other| {
        String::from_utf16_lossy(&other).eq_ignore_ascii_case(&program.display().to_string())
    })
}

/// On the kinds of network where other devices can reach Tether already.
pub fn let_browsers_in(program: &Path) -> Result<()> {
    // SAFETY: a plain COM call on a live object.
    let same = find(&DEVICES).and_then(|rule| unsafe { rule.Profiles() });
    let profiles = same.unwrap_or_else(|_| profiles(false));
    replace(&BROWSERS, Some((program, profiles))).map(|_| ())
}

/// Brings back what [`allow`] returned.
pub fn restore(program: &Path, before: Option<i32>) -> Result<()> {
    replace(&DEVICES, before.map(|profiles| (program, profiles))).map(|_| ())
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
            let page = rule(&BROWSERS, program, profiles(public)).unwrap();
            let rule = rule(&DEVICES, program, profiles(public)).unwrap();
            // SAFETY: plain COM calls on a live object.
            unsafe {
                assert_eq!(rule.Profiles().unwrap(), expected);
                assert_eq!(rule.Protocol().unwrap(), 17);
                assert_eq!(page.Protocol().unwrap(), 6);
                assert_eq!(page.LocalPorts().unwrap(), BSTR::from("48711"));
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
