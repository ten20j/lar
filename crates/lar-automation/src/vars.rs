//! The variables visible to templates while a run executes: `trigger`, `wait`, `repeat`, script
//! fields and `response_variable`s.

use std::collections::BTreeMap;

use serde_json::Value;

/// A set of named values. Cloning is how a nested sequence gets its own scope (D12).
#[derive(Clone, Debug, Default)]
pub struct Vars(BTreeMap<String, Value>);

impl Vars {
    /// No variables.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets `k`, replacing any earlier value.
    pub fn set(&mut self, k: &str, v: Value) {
        self.0.insert(k.to_owned(), v);
    }

    /// The value of `k`, if set.
    pub fn get(&self, k: &str) -> Option<&Value> {
        self.0.get(k)
    }

    /// All variables as the context object of one template render.
    pub fn to_template_value(&self) -> minijinja::Value {
        minijinja::Value::from(
            self.0
                .iter()
                .map(|(k, v)| (k.clone(), to_template(v)))
                .collect::<BTreeMap<_, _>>(),
        )
    }
}

/// Converts by hand because minijinja's `serde` feature is not enabled (it would add a dependency edge).
fn to_template(v: &Value) -> minijinja::Value {
    match v {
        Value::Null => minijinja::Value::from(()),
        Value::Bool(b) => minijinja::Value::from(*b),
        Value::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
            (Some(i), _, _) => minijinja::Value::from(i),
            (None, Some(u), _) => minijinja::Value::from(u),
            (None, None, Some(f)) => minijinja::Value::from(f),
            (None, None, None) => minijinja::Value::from(()),
        },
        Value::String(s) => minijinja::Value::from(s.as_str()),
        Value::Array(a) => minijinja::Value::from(a.iter().map(to_template).collect::<Vec<_>>()),
        Value::Object(o) => minijinja::Value::from(
            o.iter()
                .map(|(k, v)| (k.clone(), to_template(v)))
                .collect::<BTreeMap<_, _>>(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_get_and_overwrite() {
        let mut v = Vars::new();
        assert!(v.get("a").is_none());
        v.set("a", serde_json::json!(1));
        v.set("a", serde_json::json!(2));
        assert_eq!(v.get("a"), Some(&serde_json::json!(2)));
    }

    #[test]
    fn clone_is_independent() {
        let mut v = Vars::new();
        v.set("a", serde_json::json!(1));
        let mut child = v.clone();
        child.set("b", serde_json::json!(true));
        assert!(v.get("b").is_none());
        assert_eq!(child.get("a"), Some(&serde_json::json!(1)));
    }

    #[test]
    fn template_value_exposes_keys() {
        let mut v = Vars::new();
        v.set("repeat", serde_json::json!({"index": 3}));
        let t = v.to_template_value();
        let index = t
            .get_attr("repeat")
            .and_then(|r| r.get_attr("index"))
            .unwrap();
        assert_eq!(index.as_i64(), Some(3));
    }
}
