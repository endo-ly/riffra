//! Content-addressed storage for the large values a revision refers to.
//!
//! A revision document names each VST3 plugin state and each Score body by
//! its SHA-256, and the bytes live in `blobs/` beside it. Inline values would
//! make every revision carry the megabytes a sampler holds.

use riffra_core::{CreativeSession, RevisionMeta, serialize_revision_json};
use serde::{
    Deserialize, Serialize, Serializer,
    ser::{
        Error as SerError, Impossible, SerializeMap, SerializeSeq, SerializeStruct,
        SerializeStructVariant, SerializeTuple, SerializeTupleStruct, SerializeTupleVariant,
    },
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    collections::{BTreeSet, HashMap, HashSet},
    fmt::Display,
    fs, io,
    marker::PhantomData,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const HASH_HEX_CHARS: usize = 64;
const PLUGIN_STATE_HASH_HEX_CHARS: usize = 16;

/// How one blob-owning Session field is stored in a revision document.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "storage", rename_all = "camelCase", deny_unknown_fields)]
enum StoredBlob {
    Inline { value: String },
    Ref { sha256: String },
}

/// One value's hash, kept beside the value that owns its address.
#[derive(Debug)]
struct HashedValue {
    value: Arc<str>,
    hash: String,
}

/// What one Project's blob store already holds, shared by the clones of that
/// Project.
#[derive(Clone, Debug, Default)]
pub(crate) struct BlobCache {
    stored: Arc<Mutex<HashSet<String>>>,
    /// Hashes of the values a live Session still holds, so an unchanged plugin
    /// state or Score body is hashed once instead of on every revision.
    hashes: Arc<Mutex<HashMap<usize, HashedValue>>>,
}

impl BlobCache {
    /// Returns the hash of `value`, which stays hashed by identity for as long
    /// as a Session holds it.
    fn hash(&self, value: &Arc<str>) -> io::Result<String> {
        self.memoized_hash(value, |text| Ok(sha256_hex(text.as_bytes())))
    }

    /// Returns the result of hashing `value` with `compute`, memoized by the
    /// identity of `value` while a Session holds it.
    pub(crate) fn memoized_hash(
        &self,
        value: &Arc<str>,
        compute: impl FnOnce(&str) -> io::Result<String>,
    ) -> io::Result<String> {
        let key = value.as_ptr() as usize;
        let mut hashes = self
            .hashes
            .lock()
            .map_err(|_| io::Error::other("blob hash cache lock was poisoned"))?;
        if let Some(known) = hashes.get(&key)
            && Arc::ptr_eq(&known.value, value)
        {
            return Ok(known.hash.clone());
        }
        let hash = compute(value)?;
        hashes.retain(|_, known| Arc::strong_count(&known.value) > 1);
        hashes.insert(
            key,
            HashedValue {
                value: Arc::clone(value),
                hash: hash.clone(),
            },
        );
        Ok(hash)
    }
}

/// Computes the short content hash of VST3 plugin state delivered to
/// clients, memoized by the identity of the shared state value.
#[derive(Clone, Debug, Default)]
pub struct PluginStateHasher {
    cache: BlobCache,
}

impl PluginStateHasher {
    /// Returns the first 16 hexadecimal characters of the SHA-256 of `state`.
    ///
    /// # Errors
    /// Returns an error when the internal hash cache lock was poisoned.
    pub fn hash(&self, state: &Arc<str>) -> io::Result<String> {
        let mut hash = self.cache.hash(state)?;
        hash.truncate(PLUGIN_STATE_HASH_HEX_CHARS);
        Ok(hash)
    }
}

/// Returns the lowercase hexadecimal SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut hex = String::with_capacity(HASH_HEX_CHARS);
    for byte in Sha256::digest(bytes) {
        hex.push(HEX[usize::from(byte >> 4)] as char);
        hex.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    hex
}

/// The blobs of one Project.
pub(crate) struct BlobStore {
    directory: PathBuf,
    cache: BlobCache,
}

impl BlobStore {
    pub(crate) fn new(project_dir: &Path, cache: BlobCache) -> Self {
        Self {
            directory: project_dir.join("blobs"),
            cache,
        }
    }

    /// Serializes one revision while replacing every plugin state and Score
    /// body with a reference to the blob that now holds it.
    pub(crate) fn externalize(
        self,
        meta: &RevisionMeta,
        session: &CreativeSession,
    ) -> io::Result<(Vec<u8>, BTreeSet<String>)> {
        let mut values = Vec::new();
        session.for_each_plugin(|plugin| {
            if let Some(state) = &plugin.state_data {
                values.push(Arc::clone(state));
            }
        });
        if let Some(source) = &session.score_source {
            values.push(Arc::clone(&source.yaml));
        }
        let mut hashes = HashMap::with_capacity(values.len());
        for value in &values {
            let key = value.as_ptr() as usize;
            if let std::collections::hash_map::Entry::Vacant(entry) = hashes.entry(key) {
                entry.insert(self.cache.hash(value)?);
            }
        }
        let context = ExternalizeContext::new(self, hashes);
        let serialized = serialize_revision_json(
            meta,
            &Externalized {
                value: session,
                context: &context,
            },
        );
        let payload = match serialized {
            Ok(payload) => payload,
            Err(error) => {
                if let Some(error) = context.failure.borrow_mut().take() {
                    return Err(error);
                }
                return Err(io::Error::new(io::ErrorKind::InvalidData, error));
            }
        };
        Ok((payload, context.blobs.into_inner()))
    }

    /// Replaces every blob reference in `session` with the value it names.
    pub(crate) fn hydrate(&self, session: Value) -> io::Result<CreativeSession> {
        let mut session = session;
        self.hydrate_value(&mut session, true)?;
        serde_json::from_value(session)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    /// Replaces every blob reference in `session` without reading its bytes,
    /// so revision metadata can be derived even when a blob is missing.
    pub(crate) fn hydrate_metadata(&self, session: Value) -> io::Result<CreativeSession> {
        let mut session = session;
        self.hydrate_value(&mut session, false)?;
        serde_json::from_value(session)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    fn hydrate_value(&self, value: &mut Value, read: bool) -> io::Result<()> {
        match value {
            Value::Object(fields) => {
                for (key, field) in fields {
                    if matches!(key.as_str(), "stateData" | "yaml") {
                        match field {
                            Value::String(_) => continue,
                            Value::Object(_) => {
                                let stored = std::mem::replace(field, Value::Null);
                                let blob: StoredBlob =
                                    serde_json::from_value(stored).map_err(|error| {
                                        io::Error::new(
                                            io::ErrorKind::InvalidData,
                                            format!("stored blob is invalid: {error}"),
                                        )
                                    })?;
                                let text = match blob {
                                    StoredBlob::Inline { value } => value,
                                    StoredBlob::Ref { sha256 } if read => self.read(&sha256)?,
                                    StoredBlob::Ref { .. } => String::new(),
                                };
                                *field = Value::String(text);
                                continue;
                            }
                            _ => {
                                return Err(io::Error::new(
                                    io::ErrorKind::InvalidData,
                                    "stored blob must be an object or string",
                                ));
                            }
                        }
                    }
                    self.hydrate_value(field, read)?;
                }
            }
            Value::Array(items) => {
                for item in items {
                    self.hydrate_value(item, read)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Removes the blobs that are not in `referenced`, and the leftovers of
    /// interrupted stores that are old enough to be collected.
    pub(crate) fn remove_unreferenced(&self, referenced: &BTreeSet<String>) -> io::Result<()> {
        let entries = match fs::read_dir(&self.directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        let mut stored = self
            .cache
            .stored
            .lock()
            .map_err(|_| io::Error::other("blob store cache lock was poisoned"))?;
        for entry in entries {
            let entry = entry?;
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            if name.starts_with('.') {
                if crate::atomic_io::temporary_file_is_stale(&entry.metadata()?)
                    && let Err(error) = fs::remove_file(entry.path())
                    && error.kind() != io::ErrorKind::NotFound
                {
                    return Err(error);
                }
            } else if let Some(hash) = name.strip_suffix(".bin")
                && !referenced.contains(hash)
            {
                match fs::remove_file(entry.path()) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
                stored.remove(hash);
            }
        }
        Ok(())
    }

    fn store_hashed(&self, value: &str, hash: String) -> io::Result<String> {
        let path = self.directory.join(format!("{hash}.bin"));
        let mut stored = self
            .cache
            .stored
            .lock()
            .map_err(|_| io::Error::other("blob store cache lock was poisoned"))?;
        if stored.contains(&hash) && path.is_file() {
            return Ok(hash);
        }
        stored.remove(&hash);
        if !path.is_file() {
            crate::atomic_io::write_atomic(&path, value.as_bytes())?;
        }
        stored.insert(hash.clone());
        Ok(hash)
    }

    fn read(&self, hash: &str) -> io::Result<String> {
        if hash.len() != HASH_HEX_CHARS || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "blob reference is malformed",
            ));
        }
        let path = self.directory.join(format!("{hash}.bin"));
        fs::read_to_string(&path).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!(
                    "blob {hash} is missing from the Project ({}): {error}",
                    path.display()
                ),
            )
        })
    }
}

struct ExternalizeContext {
    store: BlobStore,
    hashes: HashMap<usize, String>,
    blobs: RefCell<BTreeSet<String>>,
    failure: RefCell<Option<io::Error>>,
}

impl ExternalizeContext {
    fn new(store: BlobStore, hashes: HashMap<usize, String>) -> Self {
        Self {
            store,
            hashes,
            blobs: RefCell::new(BTreeSet::new()),
            failure: RefCell::new(None),
        }
    }

    fn store_text<E: SerError>(&self, text: &str) -> Result<String, E> {
        let hash = self
            .hashes
            .get(&(text.as_ptr() as usize))
            .cloned()
            .unwrap_or_else(|| sha256_hex(text.as_bytes()));
        let hash = self.store.store_hashed(text, hash).map_err(|error| {
            let message = error.to_string();
            *self.failure.borrow_mut() = Some(error);
            E::custom(message)
        })?;
        self.blobs.borrow_mut().insert(hash.clone());
        Ok(hash)
    }
}

struct Externalized<'a, T: ?Sized> {
    value: &'a T,
    context: &'a ExternalizeContext,
}

impl<T: ?Sized + Serialize> Serialize for Externalized<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.value.serialize(Externalizing {
            inner: serializer,
            context: self.context,
        })
    }
}

struct Externalizing<'a, S> {
    inner: S,
    context: &'a ExternalizeContext,
}

macro_rules! delegate_scalar {
    ($($method:ident($ty:ty)),* $(,)?) => {
        $(
            fn $method(self, value: $ty) -> Result<Self::Ok, Self::Error> {
                self.inner.$method(value)
            }
        )*
    };
}

impl<'a, S: Serializer> Serializer for Externalizing<'a, S> {
    type Ok = S::Ok;
    type Error = S::Error;
    type SerializeSeq = ExternalizingSeq<'a, S::SerializeSeq>;
    type SerializeTuple = ExternalizingTuple<'a, S::SerializeTuple>;
    type SerializeTupleStruct = ExternalizingTupleStruct<'a, S::SerializeTupleStruct>;
    type SerializeTupleVariant = ExternalizingTupleVariant<'a, S::SerializeTupleVariant>;
    type SerializeMap = ExternalizingMap<'a, S::SerializeMap>;
    type SerializeStruct = ExternalizingStruct<'a, S::SerializeStruct>;
    type SerializeStructVariant = ExternalizingStructVariant<'a, S::SerializeStructVariant>;

    delegate_scalar!(
        serialize_bool(bool),
        serialize_i8(i8),
        serialize_i16(i16),
        serialize_i32(i32),
        serialize_i64(i64),
        serialize_i128(i128),
        serialize_u8(u8),
        serialize_u16(u16),
        serialize_u32(u32),
        serialize_u64(u64),
        serialize_u128(u128),
        serialize_f32(f32),
        serialize_f64(f64),
        serialize_char(char),
        serialize_str(&str),
        serialize_bytes(&[u8]),
    );

    fn serialize_none(self) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_none()
    }

    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<Self::Ok, Self::Error> {
        let context = self.context;
        self.inner.serialize_some(&Externalized { value, context })
    }

    fn serialize_unit(self) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_unit()
    }

    fn serialize_unit_struct(self, name: &'static str) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_unit_struct(name)
    }

    fn serialize_unit_variant(
        self,
        name: &'static str,
        variant_index: u32,
        variant: &'static str,
    ) -> Result<Self::Ok, Self::Error> {
        self.inner
            .serialize_unit_variant(name, variant_index, variant)
    }

    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        name: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Self::Error> {
        let context = self.context;
        self.inner
            .serialize_newtype_struct(name, &Externalized { value, context })
    }

    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        name: &'static str,
        variant_index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Self::Error> {
        let context = self.context;
        self.inner.serialize_newtype_variant(
            name,
            variant_index,
            variant,
            &Externalized { value, context },
        )
    }

    fn serialize_seq(self, len: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        let context = self.context;
        Ok(ExternalizingSeq {
            inner: self.inner.serialize_seq(len)?,
            context,
        })
    }

    fn serialize_tuple(self, len: usize) -> Result<Self::SerializeTuple, Self::Error> {
        let context = self.context;
        Ok(ExternalizingTuple {
            inner: self.inner.serialize_tuple(len)?,
            context,
        })
    }

    fn serialize_tuple_struct(
        self,
        name: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleStruct, Self::Error> {
        let context = self.context;
        Ok(ExternalizingTupleStruct {
            inner: self.inner.serialize_tuple_struct(name, len)?,
            context,
        })
    }

    fn serialize_tuple_variant(
        self,
        name: &'static str,
        variant_index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleVariant, Self::Error> {
        let context = self.context;
        Ok(ExternalizingTupleVariant {
            inner: self
                .inner
                .serialize_tuple_variant(name, variant_index, variant, len)?,
            context,
        })
    }

    fn serialize_map(self, len: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        let context = self.context;
        Ok(ExternalizingMap {
            inner: self.inner.serialize_map(len)?,
            context,
        })
    }

    fn serialize_struct(
        self,
        name: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        let context = self.context;
        Ok(ExternalizingStruct {
            inner: self.inner.serialize_struct(name, len)?,
            context,
        })
    }

    fn serialize_struct_variant(
        self,
        name: &'static str,
        variant_index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStructVariant, Self::Error> {
        let context = self.context;
        Ok(ExternalizingStructVariant {
            inner: self
                .inner
                .serialize_struct_variant(name, variant_index, variant, len)?,
            context,
        })
    }

    fn collect_str<T: ?Sized + Display>(self, value: &T) -> Result<Self::Ok, Self::Error> {
        self.inner.collect_str(value)
    }

    fn is_human_readable(&self) -> bool {
        self.inner.is_human_readable()
    }
}

macro_rules! sequence_serializer {
    ($wrapper:ident, $trait:ident, $method:ident) => {
        struct $wrapper<'a, S> {
            inner: S,
            context: &'a ExternalizeContext,
        }

        impl<S: $trait> $trait for $wrapper<'_, S> {
            type Ok = S::Ok;
            type Error = S::Error;

            fn $method<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
                let context = self.context;
                self.inner.$method(&Externalized { value, context })
            }

            fn end(self) -> Result<Self::Ok, Self::Error> {
                self.inner.end()
            }
        }
    };
}

sequence_serializer!(ExternalizingSeq, SerializeSeq, serialize_element);
sequence_serializer!(ExternalizingTuple, SerializeTuple, serialize_element);
sequence_serializer!(
    ExternalizingTupleStruct,
    SerializeTupleStruct,
    serialize_field
);
sequence_serializer!(
    ExternalizingTupleVariant,
    SerializeTupleVariant,
    serialize_field
);

struct ExternalizingMap<'a, S> {
    inner: S,
    context: &'a ExternalizeContext,
}

impl<S: SerializeMap> SerializeMap for ExternalizingMap<'_, S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<(), Self::Error> {
        let context = self.context;
        self.inner.serialize_key(&Externalized {
            value: key,
            context,
        })
    }

    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        let context = self.context;
        self.inner.serialize_value(&Externalized { value, context })
    }

    fn serialize_entry<K: ?Sized + Serialize, V: ?Sized + Serialize>(
        &mut self,
        key: &K,
        value: &V,
    ) -> Result<(), Self::Error> {
        let context = self.context;
        self.inner.serialize_entry(
            &Externalized {
                value: key,
                context,
            },
            &Externalized { value, context },
        )
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.inner.end()
    }
}

fn is_blob_field(key: &str) -> bool {
    matches!(key, "stateData" | "yaml")
}

macro_rules! externalize_field {
    ($inner:expr, $context:expr, $key:expr, $value:expr) => {{
        let context = $context;
        if is_blob_field($key) {
            $inner.serialize_field(
                $key,
                &StoredBlobField {
                    value: $value,
                    context,
                },
            )
        } else {
            $inner.serialize_field(
                $key,
                &Externalized {
                    value: $value,
                    context,
                },
            )
        }
    }};
}

struct ExternalizingStruct<'a, S> {
    inner: S,
    context: &'a ExternalizeContext,
}

impl<S: SerializeStruct> SerializeStruct for ExternalizingStruct<'_, S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        externalize_field!(self.inner, self.context, key, value)
    }

    fn skip_field(&mut self, key: &'static str) -> Result<(), Self::Error> {
        self.inner.skip_field(key)
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.inner.end()
    }
}

struct ExternalizingStructVariant<'a, S> {
    inner: S,
    context: &'a ExternalizeContext,
}

impl<S: SerializeStructVariant> SerializeStructVariant for ExternalizingStructVariant<'_, S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        externalize_field!(self.inner, self.context, key, value)
    }

    fn skip_field(&mut self, key: &'static str) -> Result<(), Self::Error> {
        self.inner.skip_field(key)
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.inner.end()
    }
}

struct StoredBlobField<'a, T: ?Sized> {
    value: &'a T,
    context: &'a ExternalizeContext,
}

enum CapturedBlob {
    Ref(String),
    Unchanged,
}

impl<T: ?Sized + Serialize> Serialize for StoredBlobField<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let captured = self.value.serialize(BlobCapture::<S::Error> {
            context: self.context,
            error: PhantomData,
        })?;
        match captured {
            CapturedBlob::Ref(sha256) => StoredBlob::Ref { sha256 }.serialize(serializer),
            CapturedBlob::Unchanged => serializer.serialize_none(),
        }
    }
}

struct BlobCapture<'a, E> {
    context: &'a ExternalizeContext,
    error: PhantomData<E>,
}

const BLOB_VALUE_ERROR: &str = "stored blob value must be a string";

macro_rules! reject_blob_value {
    ($($method:ident($($ty:ty),*)),* $(,)?) => {
        $(
            fn $method(self $(, _: $ty)*) -> Result<Self::Ok, Self::Error> {
                Err(E::custom(BLOB_VALUE_ERROR))
            }
        )*
    };
}

impl<E: SerError> Serializer for BlobCapture<'_, E> {
    type Ok = CapturedBlob;
    type Error = E;
    type SerializeSeq = Impossible<CapturedBlob, E>;
    type SerializeTuple = Impossible<CapturedBlob, E>;
    type SerializeTupleStruct = Impossible<CapturedBlob, E>;
    type SerializeTupleVariant = Impossible<CapturedBlob, E>;
    type SerializeMap = Impossible<CapturedBlob, E>;
    type SerializeStruct = Impossible<CapturedBlob, E>;
    type SerializeStructVariant = Impossible<CapturedBlob, E>;

    reject_blob_value!(
        serialize_bool(bool),
        serialize_i8(i8),
        serialize_i16(i16),
        serialize_i32(i32),
        serialize_i64(i64),
        serialize_i128(i128),
        serialize_u8(u8),
        serialize_u16(u16),
        serialize_u32(u32),
        serialize_u64(u64),
        serialize_u128(u128),
        serialize_f32(f32),
        serialize_f64(f64),
        serialize_char(char),
        serialize_bytes(&[u8]),
        serialize_unit(),
        serialize_unit_struct(&'static str),
        serialize_unit_variant(&'static str, u32, &'static str),
    );

    fn serialize_str(self, value: &str) -> Result<Self::Ok, Self::Error> {
        self.context.store_text(value).map(CapturedBlob::Ref)
    }

    fn serialize_none(self) -> Result<Self::Ok, Self::Error> {
        Ok(CapturedBlob::Unchanged)
    }

    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<Self::Ok, Self::Error> {
        value.serialize(self)
    }

    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Self::Error> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        _variant_index: u32,
        _variant: &'static str,
        _value: &T,
    ) -> Result<Self::Ok, Self::Error> {
        Err(E::custom(BLOB_VALUE_ERROR))
    }

    fn serialize_seq(self, _len: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        Err(E::custom(BLOB_VALUE_ERROR))
    }

    fn serialize_tuple(self, _len: usize) -> Result<Self::SerializeTuple, Self::Error> {
        Err(E::custom(BLOB_VALUE_ERROR))
    }

    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeTupleStruct, Self::Error> {
        Err(E::custom(BLOB_VALUE_ERROR))
    }

    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        _variant: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeTupleVariant, Self::Error> {
        Err(E::custom(BLOB_VALUE_ERROR))
    }

    fn serialize_map(self, _len: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        Err(E::custom(BLOB_VALUE_ERROR))
    }

    fn serialize_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        Err(E::custom(BLOB_VALUE_ERROR))
    }

    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        _variant: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeStructVariant, Self::Error> {
        Err(E::custom(BLOB_VALUE_ERROR))
    }
}

/// Collects every blob reference written in a stored session document.
pub(crate) fn blob_references(session: &Value) -> BTreeSet<String> {
    let mut references = BTreeSet::new();
    collect_blob_references(session, &mut references);
    references
}

fn collect_blob_references(value: &Value, references: &mut BTreeSet<String>) {
    match value {
        Value::Object(fields) => {
            for (key, field) in fields {
                if matches!(key.as_str(), "stateData" | "yaml")
                    && let Value::Object(_) = field
                {
                    if let Ok(StoredBlob::Ref { sha256 }) =
                        serde_json::from_value::<StoredBlob>(field.clone())
                    {
                        references.insert(sha256);
                    }
                    continue;
                }
                collect_blob_references(field, references);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_blob_references(item, references);
            }
        }
        _ => {}
    }
}
