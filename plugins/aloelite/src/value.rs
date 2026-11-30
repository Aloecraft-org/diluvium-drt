//! How a call's values cross into aloelite-api and back: MessagePack, which
//! is both what the plugin channel carries and the Mount API's own value
//! model.
//!
//! ## surface block
//!
//! - [`Msg`]: a MessagePack value in argument position
//!   (`aloelite_api::Value`).
//! - [`Rmp`]: the pair of value types a dispatch is built through
//!   (`aloelite_api::Surface`): a [`Msg`] in, an `rmpv::Value` out.
//!
//! The rules are aloelite-extism's, which speaks the same wire: an integer
//! must be an integer (a float is refused, not rounded), a string is taken
//! where bytes are wanted, and a key present with `nil` is a key the caller
//! wrote. Records go out as maps with the spec's field names, bytes as
//! `bin`, which a program reads as a string.

use aloelite_api::{Surface, Value};
use rmpv::Value as Mp;
use serde::Serialize;

/// A MessagePack value in argument position. A wrapper only because both
/// the trait and `rmpv::Value` are someone else's.
#[derive(Clone, Debug, PartialEq)]
pub struct Msg(pub Mp);

/// The plugin's pair of value types.
pub struct Rmp;

impl Surface for Rmp {
    type In = Msg;
    type Out = Mp;

    fn record<T: Serialize + ?Sized>(value: &T) -> Mp {
        let bytes = rmp_serde::to_vec_named(value).expect("records serialize");
        rmpv::decode::read_value(&mut &bytes[..]).expect("what rmp-serde wrote reads back")
    }

    fn bytes(b: &[u8]) -> Mp {
        Mp::Binary(b.to_vec())
    }

    fn unit() -> Mp {
        Mp::Nil
    }

    fn null() -> Mp {
        Mp::Nil
    }
}

// depth: the inbound questions

impl Value for Msg {
    const WANTED_INT: &'static str = "an integer (not a float)";
    const WANTED_BYTES: &'static str = "bytes (a string)";
    const WANTED_MAP: &'static str = "a table of strings";
    const WANTED_OBJECT: &'static str = "a table with string keys";
    const WANTED_LIST: &'static str = "a list";

    fn is_absent(&self) -> bool {
        self.0.is_nil()
    }

    fn as_str(&self) -> Option<String> {
        match &self.0 {
            Mp::String(s) => s.as_str().map(str::to_owned),
            _ => None,
        }
    }

    fn as_bytes(&self) -> Option<Vec<u8>> {
        match &self.0 {
            Mp::Binary(b) => Some(b.clone()),
            Mp::String(s) => Some(s.as_bytes().to_vec()),
            _ => None,
        }
    }

    fn as_int(&self) -> Option<i64> {
        match &self.0 {
            Mp::Integer(i) => i.as_i64(),
            _ => None,
        }
    }

    fn as_bool(&self) -> Option<bool> {
        self.0.as_bool()
    }

    fn is_oversized_int(&self) -> bool {
        matches!(self.0, Mp::Integer(_)) && self.as_int().is_none()
    }

    fn entries(&self) -> Option<Vec<(String, Msg)>> {
        let Mp::Map(pairs) = &self.0 else {
            return None;
        };
        pairs
            .iter()
            .map(|(k, v)| k.as_str().map(|k| (k.to_owned(), Msg(v.clone()))))
            .collect()
    }

    fn items(&self) -> Option<Vec<Msg>> {
        match &self.0 {
            Mp::Array(xs) => Some(xs.iter().cloned().map(Msg).collect()),
            _ => None,
        }
    }

    fn describe(&self) -> String {
        match &self.0 {
            Mp::Nil => "nil",
            Mp::Boolean(_) => "a boolean",
            Mp::Integer(_) => "an integer",
            Mp::F32(_) | Mp::F64(_) => "a float",
            Mp::String(_) => "a string",
            Mp::Binary(_) => "bytes",
            Mp::Array(_) => "a list",
            Mp::Map(_) => "a table",
            Mp::Ext(..) => "an extension value",
        }
        .to_owned()
    }
}
