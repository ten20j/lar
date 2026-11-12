//! NVM backup (D69, card BK): radio off, read in chunks, radio back on, also after an error.

#![allow(unused_variables)] // body is `todo!()` until card BK

use crate::Error;
use crate::serial::link::Link;

/// Reads the whole NVM. `progress` gets (bytes read, total).
pub(crate) async fn read_nvm(
    link: &Link,
    progress: &(dyn Fn(usize, usize) + Send + Sync),
) -> Result<Vec<u8>, Error> {
    todo!("card BK")
}
