//! Hand-written `Deserialize` impls for the model types that accept HA's several spellings.
//! Stubs until card C1.

use serde::{Deserialize, Deserializer};

use crate::model::{Automation, Condition, DurationSpec, Field, Script, Step, Trigger};

macro_rules! stub_deserialize {
    ($($ty:ty),* $(,)?) => {$(
        impl<'de> Deserialize<'de> for $ty {
            fn deserialize<D: Deserializer<'de>>(_deserializer: D) -> Result<Self, D::Error> {
                todo!("card C1")
            }
        }
    )*};
}

stub_deserialize!(
    Automation,
    Script,
    Field,
    Trigger,
    Condition,
    Step,
    DurationSpec
);
