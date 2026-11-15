//! Which plugins are compiled in. Each is behind a cargo feature of the same name.

use lar_plugin_api::Integration;

/// The domains of every plugin compiled into this build, in a fixed order.
#[allow(dead_code)] // card W2 (the hub's plugin list) uses it
pub fn compiled_in() -> &'static [&'static str] {
    &[
        #[cfg(feature = "airplay")]
        "airplay",
        #[cfg(feature = "alarm")]
        "alarm",
        #[cfg(feature = "deco")]
        "deco",
        #[cfg(feature = "dyson")]
        "dyson",
        #[cfg(feature = "home_connect")]
        "home_connect",
        #[cfg(feature = "lg_thinq")]
        "lg_thinq",
        #[cfg(feature = "ntfy")]
        "ntfy",
        #[cfg(feature = "pushover")]
        "pushover",
        #[cfg(feature = "zwave")]
        "zwave",
    ]
}

/// A fresh, unconfigured plugin for a config file stem, if one is compiled in.
pub fn new_plugin(domain: &str) -> Option<Box<dyn Integration>> {
    match domain {
        #[cfg(feature = "airplay")]
        "airplay" => Some(Box::new(lar_plugin_airplay::Airplay::default())),
        #[cfg(feature = "alarm")]
        "alarm" => Some(Box::new(lar_plugin_alarm::Alarm::default())),
        #[cfg(feature = "deco")]
        "deco" => Some(Box::new(lar_plugin_deco::Deco::default())),
        #[cfg(feature = "dyson")]
        "dyson" => Some(Box::new(lar_plugin_dyson::Dyson::default())),
        #[cfg(feature = "home_connect")]
        "home_connect" => Some(Box::new(lar_plugin_home_connect::HomeConnect::default())),
        #[cfg(feature = "lg_thinq")]
        "lg_thinq" => Some(Box::new(lar_plugin_lg_thinq::LgThinq::default())),
        #[cfg(feature = "ntfy")]
        "ntfy" => Some(Box::new(lar_plugin_ntfy::Ntfy::default())),
        #[cfg(feature = "pushover")]
        "pushover" => Some(Box::new(lar_plugin_pushover::Pushover::default())),
        #[cfg(feature = "zwave")]
        "zwave" => Some(Box::new(lar_plugin_zwave::Zwave::default())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "zwave")]
    #[test]
    fn zwave_is_compiled_in() {
        assert!(compiled_in().contains(&"zwave"));
    }

    #[cfg(feature = "alarm")]
    #[test]
    fn alarm_is_compiled_in() {
        assert!(compiled_in().contains(&"alarm"));
        assert_eq!(new_plugin("alarm").unwrap().domain(), "alarm");
    }

    #[cfg(feature = "airplay")]
    #[test]
    fn airplay_is_compiled_in() {
        assert!(compiled_in().contains(&"airplay"));
    }

    #[test]
    fn every_compiled_in_domain_builds_a_plugin_with_that_domain() {
        for domain in compiled_in() {
            let plugin = new_plugin(domain).unwrap_or_else(|| panic!("no plugin for {domain}"));
            assert_eq!(plugin.domain(), *domain);
        }
        assert!(new_plugin("no_such_plugin").is_none());
    }
}
