//! Wake Up (0x84): the commands Lar sends (card CC).

#![allow(unused_variables)] // bodies are `todo!()` until card CC

use crate::NodeId;

/// Wake Up No More Information: the sensor may sleep again.
pub fn wake_up_no_more_information() -> Vec<u8> {
    todo!("card CC")
}

/// Wake Up Interval Get.
pub fn wake_up_interval_get() -> Vec<u8> {
    todo!("card CC")
}

/// Wake Up Interval Set: the interval and the node that gets the notifications.
pub fn wake_up_interval_set(seconds: u32, node: NodeId) -> Vec<u8> {
    todo!("card CC")
}
