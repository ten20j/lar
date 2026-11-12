//! `zwave-cli info`: the stick and its nodes.

use std::path::Path;

use lar_zwave::security::Keys;

use crate::port;

/// The generic device class in words. From Z-Wave JS's device class table
/// (`packages/config/config/deviceClasses.json`) and the Z-Wave Alliance's device class list.
pub(crate) fn generic_class_name(generic: u8) -> Option<&'static str> {
    Some(match generic {
        0x01 => "remote controller",
        0x02 => "static controller",
        0x03 => "AV control point",
        0x04 => "display",
        0x05 => "network extender",
        0x06 => "appliance",
        0x07 => "notification sensor",
        0x08 => "thermostat",
        0x09 => "window covering",
        0x0F => "repeater slave",
        0x10 => "binary switch",
        0x11 => "multilevel switch",
        0x12 => "remote switch",
        0x13 => "toggle switch",
        0x16 => "Z/IP node",
        0x17 => "ventilation",
        0x18 => "security panel",
        0x20 => "binary sensor",
        0x21 => "multilevel sensor",
        0x30 => "pulse meter",
        0x31 => "meter",
        0x40 => "entry control",
        0x50 => "semi-interoperable device",
        0xA1 => "alarm sensor",
        0xFF => "non-interoperable device",
        _ => return None,
    })
}

/// The RF region from Serial API Setup (Z-Wave JS `RFRegion`).
pub(crate) fn region_name(region: u8) -> Option<&'static str> {
    Some(match region {
        0x00 => "Europe",
        0x01 => "USA",
        0x02 => "Australia / New Zealand",
        0x03 => "Hong Kong",
        0x05 => "India",
        0x06 => "Israel",
        0x07 => "Russia",
        0x08 => "China",
        0x09 => "USA (Long Range)",
        0x20 => "Japan",
        0x21 => "Korea",
        _ => return None,
    })
}

/// `zwave-cli info`.
pub(crate) async fn run(port: Option<&Path>) -> anyhow::Result<()> {
    let path = port::choose(port)?;
    let (ctrl, _events) = port::open_controller(&path, Keys::default()).await?;
    let info = ctrl.info();
    ctrl.close().await;

    println!("Port:          {}", path.display());
    println!("Library:       {}", info.library);
    println!(
        "Chip:          type {} version {}",
        info.chip.0, info.chip.1
    );
    println!(
        "Manufacturer:  0x{:04X}  product 0x{:04X}:0x{:04X}",
        info.manufacturer_id, info.product_type, info.product_id
    );
    println!("Home id:       {}", info.home_id);
    println!("Own node:      {}", info.own_node);
    match info.rf_region {
        Some(r) => match region_name(r) {
            Some(name) => println!("RF region:     {name} (0x{r:02X})"),
            None => println!("RF region:     unknown (0x{r:02X})"),
        },
        None => println!("RF region:     not reported by this stick"),
    }
    println!("Nodes:         {}", info.nodes.len());
    for node in &info.nodes {
        let how = if node.listening {
            "listening"
        } else if node.frequent_listening {
            "frequently listening"
        } else {
            "sleeping"
        };
        let class = match generic_class_name(node.generic) {
            Some(name) => name.to_string(),
            None => format!("unknown class 0x{:02X}", node.generic),
        };
        let own = if node.id == info.own_node {
            " (this stick)"
        } else {
            ""
        };
        println!(
            "  node {:>3}  {how:<20} {class} (0x{:02X}/0x{:02X}){own}",
            node.id, node.generic, node.specific
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_classes_have_words() {
        assert_eq!(generic_class_name(0x07), Some("notification sensor"));
        assert_eq!(generic_class_name(0x20), Some("binary sensor"));
        assert_eq!(generic_class_name(0x02), Some("static controller"));
        assert_eq!(generic_class_name(0x10), Some("binary switch"));
        assert_eq!(generic_class_name(0x99), None);
        assert_eq!(region_name(0x01), Some("USA"));
    }
}
