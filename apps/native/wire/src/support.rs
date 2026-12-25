pub use crate::compact::{Expanded, ShellDefault};
pub use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
pub use serde_json::Value;
pub use std::collections::BTreeMap as Map;

pub use serde::de::DeserializeOwned;
use serde::de::{DeserializeSeed, IntoDeserializer, MapAccess, Visitor, value::MapAccessDeserializer};
use std::{fmt, marker::PhantomData, ops::Deref};

/// The payload of a method that takes no arguments.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Empty {}

/// A JSON number, or one of the strings the server uses for NaN and the infinities.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Num(pub f64);

impl<'de> Deserialize<'de> for Num {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match Value::deserialize(d)? {
            Value::Number(n) => n.as_f64().map(Num).ok_or_else(|| D::Error::custom("number out of range")),
            Value::String(s) if s == "NaN" => Ok(Num(f64::NAN)),
            Value::String(s) if s == "Infinity" => Ok(Num(f64::INFINITY)),
            Value::String(s) if s == "-Infinity" => Ok(Num(f64::NEG_INFINITY)),
            _ => Err(D::Error::custom("expected a number")),
        }
    }
}

impl Serialize for Num {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            v if v.is_nan() => s.serialize_str("NaN"),
            f64::INFINITY => s.serialize_str("Infinity"),
            f64::NEG_INFINITY => s.serialize_str("-Infinity"),
            v => s.serialize_f64(v),
        }
    }
}

/// Keeps "sent as null" apart from "not sent".
pub fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// A field left out stands for the default of its type.
pub fn given<T: Default>() -> Option<T> {
    Some(T::default())
}

/// A default of the contract.
pub fn from_default<T: DeserializeOwned>(json: &str) -> Option<T> {
    Some(serde_json::from_str(json).expect("the contract's own default"))
}

/// Leaves out a value this build cannot read.
pub fn readable<'de, T: DeserializeOwned, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(d)?).ok())
}

pub fn readable_or_default<'de, T: DeserializeOwned + Default, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    readable(d).map(|value| Some(value.unwrap_or_default()))
}

/// An enum with a variant for members this build does not know.
pub trait Open {
    fn is_known(&self) -> bool;
}

impl<T: Open> Open for Option<T> {
    fn is_known(&self) -> bool {
        self.as_ref().is_none_or(T::is_known)
    }
}

/// Like `readable`, for the fields where the contract also drops members it does not know.
pub fn known<'de, T: DeserializeOwned + Open, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    readable(d).map(|value| value.filter(T::is_known))
}

pub fn known_or_default<'de, T: DeserializeOwned + Default + Open, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    known(d).map(|value| Some(value.unwrap_or_default()))
}

/// Model options, which were once an object with a field for each.
pub fn model_options<'de, T: DeserializeOwned, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    let options = match Value::deserialize(d)? {
        Value::Object(options) => options.into_iter().filter_map(model_option).collect(),
        options => options,
    };
    Ok(serde_json::from_value(options).ok())
}

fn model_option((id, value): (String, Value)) -> Option<Value> {
    let value = match value {
        Value::String(text) => Value::from(Some(text.trim()).filter(|text| !text.is_empty())?),
        Value::Bool(_) => value,
        _ => return None,
    };
    let id = Some(id.trim()).filter(|id| !id.is_empty())?;
    Some(serde_json::json!({ "id": id, "value": value }))
}

/// A list the contract lets grow new kinds of elements: the ones this build cannot read are left out.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Lenient<T>(pub Vec<T>);

impl<T> Default for Lenient<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T> From<Vec<T>> for Lenient<T> {
    fn from(items: Vec<T>) -> Self {
        Self(items)
    }
}

impl<T> Deref for Lenient<T> {
    type Target = Vec<T>;
    fn deref(&self) -> &Vec<T> {
        &self.0
    }
}

impl<'de, T: DeserializeOwned> Deserialize<'de> for Lenient<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let items = Vec::<Value>::deserialize(d)?;
        Ok(Self(items.into_iter().filter_map(|item| serde_json::from_value(item).ok()).collect()))
    }
}

/// A string enum that keeps members this build does not know.
#[macro_export]
macro_rules! open_enum {
    ($name:ident { $($value:literal => $variant:ident,)* }) => {
        #[derive(Clone, Debug, PartialEq, Eq, Hash)]
        pub enum $name {
            $($variant,)*
            /// A member this build does not know.
            Other(String),
        }
        impl $name {
            pub fn as_str(&self) -> &str {
                match self { $(Self::$variant => $value,)* Self::Other(other) => other }
            }
        }
        impl $crate::support::Open for $name {
            fn is_known(&self) -> bool {
                !matches!(self, Self::Other(_))
            }
        }
        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                match value { $($value => Self::$variant,)* other => Self::Other(other.to_owned()) }
            }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                d.deserialize_str($crate::support::StrVisitor(|value: &str| Some(Self::from(value))))
            }
        }
        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }
    };
}

/// A field that only ever holds one string.
#[macro_export]
macro_rules! literal {
    ($name:ident, $value:literal) => {
        #[doc = concat!("Always `", $value, "`.")]
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
        pub struct $name;
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                d.deserialize_str($crate::support::StrVisitor(|value: &str| (value == $value).then_some(Self)))
            }
        }
        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str($value)
            }
        }
    };
}

pub struct StrVisitor<F>(pub F);

impl<T, F: FnOnce(&str) -> Option<T>> Visitor<'_> for StrVisitor<F> {
    type Value = T;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a string of the contract")
    }
    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<T, E> {
        self.0(value).ok_or_else(|| E::custom(format_args!("unexpected string {value:?}")))
    }
}

/// A union told apart by one field. A new variant decodes to `Unknown`; a known variant with a
/// body this build cannot read is an error, because skipping it would leave the state silently wrong.
#[macro_export]
macro_rules! tagged {
    ($name:ident, $tag:literal { $($($value:literal)|+ => $variant:ident($body:ty),)* } $(then $settle:path)?) => {
        #[derive(Clone, Debug, PartialEq)]
        pub enum $name {
            $($variant(Box<$body>),)*
            /// A variant this build does not know, kept as sent.
            Unknown(Value),
        }
        $(impl From<$body> for $name {
            fn from(body: $body) -> Self {
                Self::$variant(Box::new(body))
            }
        })*
        impl $crate::support::Open for $name {
            fn is_known(&self) -> bool {
                !matches!(self, Self::Unknown(_))
            }
        }
        impl $crate::support::Tagged for $name {
            const TAG: &'static str = $tag;
            fn read<'de, D: Deserializer<'de>>(tag: Option<&str>, d: D) -> Result<Self, D::Error> {
                match tag {
                    $($(Some($value))|+ => Box::<$body>::deserialize(d).map(Self::$variant)
                        .map_err(|e| D::Error::custom(format_args!("{}: {e}", tag.unwrap_or_default()))),)*
                    _ => Value::deserialize(d).map(Self::Unknown),
                }
            }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                d.deserialize_map($crate::support::TaggedVisitor::new())$(.map($settle))?
            }
        }
        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                match self { $(Self::$variant(v) => v.serialize(s),)* Self::Unknown(v) => v.serialize(s) }
            }
        }
    };
}

pub trait Tagged: Sized {
    const TAG: &'static str;
    fn read<'de, D: Deserializer<'de>>(tag: Option<&str>, d: D) -> Result<Self, D::Error>;
}

pub struct TaggedVisitor<T>(PhantomData<T>);

impl<T> TaggedVisitor<T> {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self(PhantomData)
    }
}

impl<'de, T: Tagged> Visitor<'de> for TaggedVisitor<T> {
    type Value = T;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "an object with `{}`", T::TAG)
    }
    /// Holds back only the fields sent before the tag; the rest goes straight into the variant.
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<T, A::Error> {
        let mut held: Vec<(String, Value)> = Vec::new();
        let mut tag = None;
        while let Some(key) = map.next_key::<String>()? {
            let value = map.next_value::<Value>()?;
            let is_tag = key == T::TAG;
            if is_tag {
                tag = value.as_str().map(str::to_owned);
            }
            held.push((key, value));
            if is_tag {
                break;
            }
        }
        let fields = Held { held: held.into_iter(), value: None, rest: map };
        T::read(tag.as_deref(), MapAccessDeserializer::new(fields))
    }
}

struct Held<A> {
    held: std::vec::IntoIter<(String, Value)>,
    value: Option<Value>,
    rest: A,
}

impl<'de, A: MapAccess<'de>> MapAccess<'de> for Held<A> {
    type Error = A::Error;
    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, A::Error> {
        match self.held.next() {
            Some((key, value)) => {
                self.value = Some(value);
                seed.deserialize(key.into_deserializer()).map(Some)
            }
            None => self.rest.next_key_seed(seed),
        }
    }
    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, A::Error> {
        match self.value.take() {
            Some(value) => seed.deserialize(value).map_err(A::Error::custom),
            None => self.rest.next_value_seed(seed),
        }
    }
}
