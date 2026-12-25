//! 模组和应用之间来回的内容原样传递，不在中间解析再重写：
//! 省下一次复制，对象里键的先后也不会变

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::value::RawValue;

use super::CallError;

pub type Json = Box<RawValue>;

pub fn null() -> Json {
    RawValue::NULL.to_owned()
}

/// 只会写自己的结构，写不成只可能是键不是文字
pub fn json<T: Serialize + ?Sized>(value: &T) -> Json {
    serde_json::value::to_raw_value(value).unwrap_or_else(|_| null())
}

pub fn is_null(value: &RawValue) -> bool {
    value.get() == "null"
}

/// 读成需要的样子，内容不可信
pub(crate) fn read<T: DeserializeOwned>(value: &RawValue) -> Result<T, CallError> {
    serde_json::from_str(value.get())
        .map_err(|error| CallError::new(format!("invalid arguments: {error}")))
}

/// 一个对象的各项，先后和写进来时一样
#[derive(Debug, Default)]
pub(crate) struct Fields(pub(crate) Vec<(String, Json)>);

impl Fields {
    pub(crate) fn get(&self, key: &str) -> Option<&RawValue> {
        let found = self.0.iter().find(|(name, _)| name == key);
        found.map(|(_, value)| &**value)
    }

    pub(crate) fn set(&mut self, key: String, value: Json) {
        match self.0.iter_mut().find(|(name, _)| *name == key) {
            Some((_, old)) => *old = value,
            None => self.0.push((key, value)),
        }
    }

    pub(crate) fn remove(&mut self, key: &str) {
        self.0.retain(|(name, _)| name != key);
    }
}

impl Serialize for Fields {
    fn serialize<S: serde::Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
        output.collect_map(self.0.iter().map(|(name, value)| (name, value)))
    }
}

impl<'de> serde::Deserialize<'de> for Fields {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct Reader;
        impl<'de> serde::de::Visitor<'de> for Reader {
            type Value = Fields;

            fn expecting(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                output.write_str("an object")
            }

            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                mut map: M,
            ) -> Result<Fields, M::Error> {
                let mut fields = Fields::default();
                while let Some((name, value)) = map.next_entry::<String, Json>()? {
                    fields.set(name, value);
                }
                Ok(fields)
            }
        }
        input.deserialize_map(Reader)
    }
}
