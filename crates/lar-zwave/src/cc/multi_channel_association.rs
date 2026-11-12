//! Multi Channel Association (0x8E): the commands Lar sends to set the lifeline (card CC).

#![allow(unused_variables)] // bodies are `todo!()` until card CC

use crate::NodeId;

/// Multi Channel Association Set.
pub fn multi_channel_association_set(group: u8, nodes: &[NodeId]) -> Vec<u8> {
    todo!("card CC")
}

/// Multi Channel Association Get.
pub fn multi_channel_association_get(group: u8) -> Vec<u8> {
    todo!("card CC")
}
