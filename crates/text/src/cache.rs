//! Sharded, thread-safe cache for scale-independent [`TextLayout`] results.
//!
//! Text shaping, BiDi, font fallback and line breaking depend only on the resolved body/paragraph/
//! run properties, theme colours/fonts, text rectangle, field values and font database generation —
//! never on the zoom scale or pixel offset. Caching [`Arc<TextLayout>`] eliminates repeated shaping
//! across panning, zooming, parallel strip/tile rendering and table row-height measurement.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

use deckcraft_fonts::FontDb;
use deckcraft_geom::Rect;
use deckcraft_model::Shape;
use deckcraft_model::resolve::{self, Ctx};
use deckcraft_model::text::{RunKind, TextBody};
use serde::Serialize;

use super::style::{Fields, Opts};
use super::{TextLayout, layout};

/// Number of independent cache shards to avoid lock contention across worker threads.
const SHARDS: usize = 16;
/// Maximum entries retained per shard before evicting the oldest half.
const MAX_PER_SHARD: usize = 256;
/// Skip caching very large bodies so hostile inputs do not spend time hashing or hog memory.
const MAX_CACHED_PARAS: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct CacheKey {
    h1: u64,
    h2: u64,
}

struct Entry {
    layout: Arc<TextLayout>,
    stamp: u64,
}

#[derive(Default)]
struct Shard {
    map: HashMap<CacheKey, Entry>,
    clock: u64,
}

impl Shard {
    fn get(&mut self, key: CacheKey) -> Option<Arc<TextLayout>> {
        self.clock = self.clock.wrapping_add(1);
        let clock = self.clock;
        self.map.get_mut(&key).map(|e| {
            e.stamp = clock;
            Arc::clone(&e.layout)
        })
    }

    fn insert(&mut self, key: CacheKey, layout: Arc<TextLayout>) {
        if self.map.len() >= MAX_PER_SHARD {
            let mut stamps: Vec<u64> = self.map.values().map(|e| e.stamp).collect();
            stamps.sort_unstable();
            let cutoff = stamps.get(stamps.len() / 2).copied().unwrap_or(0);
            self.map.retain(|_, e| e.stamp > cutoff);
        }
        self.clock = self.clock.wrapping_add(1);
        let stamp = self.clock;
        self.map.insert(key, Entry { layout, stamp });
    }
}

struct LayoutCache {
    shards: [Mutex<Shard>; SHARDS],
}

impl LayoutCache {
    fn global() -> &'static Self {
        static CACHE: OnceLock<LayoutCache> = OnceLock::new();
        CACHE.get_or_init(|| LayoutCache { shards: std::array::from_fn(|_| Mutex::new(Shard::default())) })
    }

    fn shard(&self, key: CacheKey) -> &Mutex<Shard> {
        &self.shards[(key.h1 as usize) & (SHARDS - 1)]
    }
}

/// Dual 64-bit streaming hasher (DefaultHasher + FNV-1a 64) producing a 128-bit fingerprint.
struct DualHasher {
    a: DefaultHasher,
    b: u64,
}

impl DualHasher {
    fn new() -> Self {
        Self { a: DefaultHasher::new(), b: 0xcbf2_9ce4_8422_2325 }
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        self.a.write(bytes);
        for &byte in bytes {
            self.b ^= u64::from(byte);
            self.b = self.b.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    fn write_u64(&mut self, v: u64) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_u8(&mut self, v: u8) {
        self.write_bytes(&[v]);
    }

    fn write_f64(&mut self, v: f64) {
        let bits = if v == 0.0 { 0u64 } else { v.to_bits() };
        self.write_u64(bits);
    }

    fn write_str(&mut self, s: &str) {
        self.write_u64(s.len() as u64);
        self.write_bytes(s.as_bytes());
    }

    fn finish(self) -> CacheKey {
        CacheKey { h1: self.a.finish(), h2: self.b }
    }
}

#[derive(Debug)]
struct HashErr;

impl fmt::Display for HashErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("hash serialization error")
    }
}

impl std::error::Error for HashErr {}

impl serde::ser::Error for HashErr {
    fn custom<T: fmt::Display>(_msg: T) -> Self {
        HashErr
    }
}

struct HashSer<'a>(&'a mut DualHasher);

impl serde::Serializer for &mut HashSer<'_> {
    type Ok = ();
    type Error = HashErr;
    type SerializeSeq = Self;
    type SerializeTuple = Self;
    type SerializeTupleStruct = Self;
    type SerializeTupleVariant = Self;
    type SerializeMap = Self;
    type SerializeStruct = Self;
    type SerializeStructVariant = Self;

    fn serialize_bool(self, v: bool) -> Result<(), HashErr> {
        self.0.write_u8(u8::from(v));
        Ok(())
    }
    fn serialize_i8(self, v: i8) -> Result<(), HashErr> {
        self.0.write_u8(v as u8);
        Ok(())
    }
    fn serialize_i16(self, v: i16) -> Result<(), HashErr> {
        self.0.write_bytes(&v.to_le_bytes());
        Ok(())
    }
    fn serialize_i32(self, v: i32) -> Result<(), HashErr> {
        self.0.write_bytes(&v.to_le_bytes());
        Ok(())
    }
    fn serialize_i64(self, v: i64) -> Result<(), HashErr> {
        self.0.write_bytes(&v.to_le_bytes());
        Ok(())
    }
    fn serialize_u8(self, v: u8) -> Result<(), HashErr> {
        self.0.write_u8(v);
        Ok(())
    }
    fn serialize_u16(self, v: u16) -> Result<(), HashErr> {
        self.0.write_bytes(&v.to_le_bytes());
        Ok(())
    }
    fn serialize_u32(self, v: u32) -> Result<(), HashErr> {
        self.0.write_bytes(&v.to_le_bytes());
        Ok(())
    }
    fn serialize_u64(self, v: u64) -> Result<(), HashErr> {
        self.0.write_u64(v);
        Ok(())
    }
    fn serialize_f32(self, v: f32) -> Result<(), HashErr> {
        let bits = if v == 0.0 { 0u32 } else { v.to_bits() };
        self.0.write_bytes(&bits.to_le_bytes());
        Ok(())
    }
    fn serialize_f64(self, v: f64) -> Result<(), HashErr> {
        self.0.write_f64(v);
        Ok(())
    }
    fn serialize_char(self, v: char) -> Result<(), HashErr> {
        self.0.write_bytes(&(v as u32).to_le_bytes());
        Ok(())
    }
    fn serialize_str(self, v: &str) -> Result<(), HashErr> {
        self.0.write_str(v);
        Ok(())
    }
    fn serialize_bytes(self, v: &[u8]) -> Result<(), HashErr> {
        self.0.write_u64(v.len() as u64);
        self.0.write_bytes(v);
        Ok(())
    }
    fn serialize_none(self) -> Result<(), HashErr> {
        self.0.write_u8(0);
        Ok(())
    }
    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<(), HashErr> {
        self.0.write_u8(1);
        value.serialize(self)
    }
    fn serialize_unit(self) -> Result<(), HashErr> {
        self.0.write_u8(2);
        Ok(())
    }
    fn serialize_unit_struct(self, _name: &'static str) -> Result<(), HashErr> {
        self.0.write_u8(3);
        Ok(())
    }
    fn serialize_unit_variant(self, _name: &'static str, variant_index: u32, _variant: &'static str) -> Result<(), HashErr> {
        self.0.write_bytes(&variant_index.to_le_bytes());
        Ok(())
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(self, _name: &'static str, value: &T) -> Result<(), HashErr> {
        value.serialize(self)
    }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        variant_index: u32,
        _variant: &'static str,
        value: &T,
    ) -> Result<(), HashErr> {
        self.0.write_bytes(&variant_index.to_le_bytes());
        value.serialize(self)
    }
    fn serialize_seq(self, len: Option<usize>) -> Result<Self::SerializeSeq, HashErr> {
        self.0.write_u64(len.unwrap_or(0) as u64);
        Ok(self)
    }
    fn serialize_tuple(self, len: usize) -> Result<Self::SerializeTuple, HashErr> {
        self.0.write_u64(len as u64);
        Ok(self)
    }
    fn serialize_tuple_struct(self, _name: &'static str, len: usize) -> Result<Self::SerializeTupleStruct, HashErr> {
        self.0.write_u64(len as u64);
        Ok(self)
    }
    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        variant_index: u32,
        _variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleVariant, HashErr> {
        self.0.write_bytes(&variant_index.to_le_bytes());
        self.0.write_u64(len as u64);
        Ok(self)
    }
    fn serialize_map(self, len: Option<usize>) -> Result<Self::SerializeMap, HashErr> {
        self.0.write_u64(len.unwrap_or(0) as u64);
        Ok(self)
    }
    fn serialize_struct(self, _name: &'static str, len: usize) -> Result<Self::SerializeStruct, HashErr> {
        self.0.write_u64(len as u64);
        Ok(self)
    }
    fn serialize_struct_variant(
        self,
        _name: &'static str,
        variant_index: u32,
        _variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStructVariant, HashErr> {
        self.0.write_bytes(&variant_index.to_le_bytes());
        self.0.write_u64(len as u64);
        Ok(self)
    }
}

impl serde::ser::SerializeSeq for &mut HashSer<'_> {
    type Ok = ();
    type Error = HashErr;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), HashErr> {
        value.serialize(&mut **self)
    }
    fn end(self) -> Result<(), HashErr> {
        self.0.write_u8(0xFE);
        Ok(())
    }
}

impl serde::ser::SerializeTuple for &mut HashSer<'_> {
    type Ok = ();
    type Error = HashErr;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), HashErr> {
        value.serialize(&mut **self)
    }
    fn end(self) -> Result<(), HashErr> {
        Ok(())
    }
}

impl serde::ser::SerializeTupleStruct for &mut HashSer<'_> {
    type Ok = ();
    type Error = HashErr;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), HashErr> {
        value.serialize(&mut **self)
    }
    fn end(self) -> Result<(), HashErr> {
        Ok(())
    }
}

impl serde::ser::SerializeTupleVariant for &mut HashSer<'_> {
    type Ok = ();
    type Error = HashErr;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), HashErr> {
        value.serialize(&mut **self)
    }
    fn end(self) -> Result<(), HashErr> {
        Ok(())
    }
}

impl serde::ser::SerializeMap for &mut HashSer<'_> {
    type Ok = ();
    type Error = HashErr;
    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<(), HashErr> {
        key.serialize(&mut **self)
    }
    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), HashErr> {
        value.serialize(&mut **self)
    }
    fn end(self) -> Result<(), HashErr> {
        self.0.write_u8(0xFD);
        Ok(())
    }
}

impl serde::ser::SerializeStruct for &mut HashSer<'_> {
    type Ok = ();
    type Error = HashErr;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, _key: &'static str, value: &T) -> Result<(), HashErr> {
        value.serialize(&mut **self)
    }
    fn end(self) -> Result<(), HashErr> {
        Ok(())
    }
}

impl serde::ser::SerializeStructVariant for &mut HashSer<'_> {
    type Ok = ();
    type Error = HashErr;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, _key: &'static str, value: &T) -> Result<(), HashErr> {
        value.serialize(&mut **self)
    }
    fn end(self) -> Result<(), HashErr> {
        Ok(())
    }
}

fn hash_ser<T: Serialize>(h: &mut DualHasher, v: &T) {
    let mut ser = HashSer(h);
    let _ = v.serialize(&mut ser);
}

fn compute_key(ctx: &Ctx, shape: &Shape, body: &TextBody, opts: &Opts) -> CacheKey {
    let mut h = DualHasher::new();
    h.write_u64(FontDb::global().generation());
    h.write_f64(opts.rect.x0);
    h.write_f64(opts.rect.y0);
    h.write_f64(opts.rect.x1);
    h.write_f64(opts.rect.y1);
    h.write_u8(u8::from(opts.no_shrink));
    h.write_u8(u8::from(shape.text_box));
    if let Some(c) = opts.prompt_color {
        h.write_bytes(&[1, c.r, c.g, c.b, c.a]);
    } else {
        h.write_u8(0);
    }
    // Theme palette, colour mapping and font scheme determine every resolved colour and font slot.
    hash_ser(&mut h, &ctx.master.theme.colors);
    hash_ser(&mut h, &ctx.master.theme.fonts);
    h.write_u64(ctx.color_map.len() as u64);
    for (k, v) in &ctx.color_map {
        h.write_str(k);
        h.write_str(v);
    }
    let bp = resolve::body(ctx, shape);
    hash_ser(&mut h, &bp);
    h.write_u64(body.paragraphs.len() as u64);
    for para in &body.paragraphs {
        h.write_u8(para.level);
        let pp = resolve::para(ctx, shape, para);
        hash_ser(&mut h, &pp);
        let end_rp = resolve::run(ctx, shape, para, &para.end_props);
        hash_ser(&mut h, &end_rp);
        h.write_u64(para.runs.len() as u64);
        for run in &para.runs {
            let rp = resolve::run(ctx, shape, para, &run.props);
            hash_ser(&mut h, &rp);
            match &run.kind {
                RunKind::Text => {
                    h.write_u8(0);
                    h.write_str(&run.text);
                }
                RunKind::Break => {
                    h.write_u8(1);
                }
                RunKind::Field { field } => {
                    h.write_u8(2);
                    h.write_str(field);
                    if let Some(val) = opts.fields.field_in(field, rp.lang.as_deref()) {
                        h.write_u8(1);
                        h.write_str(&val);
                    } else {
                        h.write_u8(0);
                        h.write_str(&run.text);
                    }
                }
                RunKind::Math { .. } => {
                    h.write_u8(3);
                    h.write_str(&run.text);
                }
            }
        }
    }
    h.finish()
}

/// Lay out a shape's text body, reusing a cached [`Arc<TextLayout>`] when the resolved inputs match.
pub fn layout_cached(ctx: &Ctx, shape: &Shape, body: &TextBody, opts: &Opts) -> Arc<TextLayout> {
    if body.paragraphs.len() > MAX_CACHED_PARAS {
        return Arc::new(layout(ctx, shape, body, opts));
    }
    let key = compute_key(ctx, shape, body, opts);
    let cache = LayoutCache::global();
    if let Some(hit) = cache.shard(key).lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(key) {
        return hit;
    }
    let built = Arc::new(layout(ctx, shape, body, opts));
    cache.shard(key).lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(key, Arc::clone(&built));
    built
}

/// Cached variant of [`super::fit_height`]: measures the natural height a text body needs.
pub fn fit_height_cached(ctx: &Ctx, shape: &Shape, body: &TextBody, rect: Rect, fields: &dyn Fields) -> f64 {
    let bp = resolve::body(ctx, shape);
    let l = layout_cached(ctx, shape, body, &Opts { rect, fields, prompt_color: None, no_shrink: true });
    l.content_height + bp.inset_t.unwrap_or(3.6) + bp.inset_b.unwrap_or(3.6)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::NoFields;
    use deckcraft_model::{LayoutType, Presentation, Xfrm, defaults};

    fn sample_shape(text: &str, w: f64, h: f64) -> (Presentation, Shape) {
        let mut p = Presentation::default();
        let lay = defaults::layout_of_kind(&p, LayoutType::TitleAndContent).unwrap();
        let mut s = defaults::new_slide(&mut p, lay).expect("slide");
        let mut body = s.shapes.remove(1);
        body.xfrm = Some(Xfrm::new(0.0, 0.0, w, h));
        body.text = Some(TextBody::from_text(text));
        s.shapes = vec![body.clone()];
        p.slides = vec![Arc::new(s)];
        (p, body)
    }

    #[test]
    fn layout_cached_hits_separates_rects_and_invalidates_on_fontdb_generation() {
        let (p, sh) = sample_shape("The quick brown fox jumps over the lazy dog repeatedly", 200.0, 300.0);
        let ctx = Ctx::for_slide(&p, &p.slides[0]).unwrap();
        let body = sh.text.as_ref().unwrap();
        let narrow = Opts { rect: Rect::new(0.0, 0.0, 140.0, 300.0), fields: &NoFields, prompt_color: None, no_shrink: false };
        let wide = Opts { rect: Rect::new(0.0, 0.0, 480.0, 300.0), fields: &NoFields, prompt_color: None, no_shrink: false };

        let expected = layout(&ctx, &sh, body, &narrow);
        let first = layout_cached(&ctx, &sh, body, &narrow);
        let second = layout_cached(&ctx, &sh, body, &narrow);
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(first.lines.len(), expected.lines.len());
        assert!((first.content_height - expected.content_height).abs() < 1e-6);

        let wider = layout_cached(&ctx, &sh, body, &wide);
        assert!(!Arc::ptr_eq(&first, &wider));
        assert!(first.lines.len() > wider.lines.len());

        let db = FontDb::global();
        let gen_before = db.generation();
        db.invalidate_catalog();
        assert!(db.generation() > gen_before);
        let after_invalidation = layout_cached(&ctx, &sh, body, &narrow);
        assert!(!Arc::ptr_eq(&first, &after_invalidation));
    }
}
