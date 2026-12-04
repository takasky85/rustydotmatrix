//! The window's renderer and the GPU caches of the tabs.
use eframe::egui;
use eframe::egui_wgpu::RenderState;
use retroimpact::emu::model::Document;
use retroimpact::emu::settings::RenderSettings;
use retroimpact::render::{build_sheet, displayed_size, dots_key, Region, Renderer, SheetBuf};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

pub struct SheetCache {
    pub key: u64,
    pub buf: SheetBuf,
    pub used: u64,
}

pub struct PageTex {
    pub key: u64,
    /// Pixels per inch the texture was rendered at.
    pub ppi: f32,
    pub region: Region,
    pub cap: (u32, u32),
    pub tex: wgpu::Texture,
    pub tid: egui::TextureId,
    pub used: u64,
}

pub struct Thumb {
    pub key: u64,
    pub tid: egui::TextureId,
    pub used: u64,
}

pub struct Gfx {
    pub renderer: Renderer,
    rs: RenderState,
    /// Textures to unregister at the start of the next frame (the current one may still be painting them).
    garbage: Vec<egui::TextureId>,
    pub frame: u64,
}

pub fn hash_of<T: Hash>(t: &T) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    t.hash(&mut h);
    h.finish()
}

pub fn settings_key(s: &RenderSettings) -> u64 {
    hash_of(&s.to_kv())
}

impl Gfx {
    pub fn new(rs: RenderState) -> Self {
        Gfx { renderer: Renderer::new(rs.device.clone(), rs.queue.clone()), rs, garbage: Vec::new(), frame: 0 }
    }

    pub fn begin_frame(&mut self) {
        self.frame += 1;
        if !self.garbage.is_empty() {
            let mut r = self.rs.renderer.write();
            for t in self.garbage.drain(..) {
                r.free_texture(&t);
            }
        }
    }

    pub fn free(&mut self, tid: egui::TextureId) {
        self.garbage.push(tid);
    }

    pub fn register(&mut self, tex: &wgpu::Texture) -> egui::TextureId {
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        self.rs.renderer.write().register_native_texture(&self.rs.device, &view, wgpu::FilterMode::Linear)
    }

    /// The uploaded dots of sheet `i`, rebuilt only when something that moves or weakens dots changed.
    pub fn sheet<'a>(&mut self, cache: &'a mut HashMap<usize, SheetCache>, doc: &Document, i: usize, s: &RenderSettings) -> &'a SheetBuf {
        let key = hash_of(&dots_key(s));
        if cache.get(&i).map_or(true, |c| c.key != key) {
            let buf = self.renderer.upload(build_sheet(&doc.pages[i], doc, s));
            cache.insert(i, SheetCache { key, buf, used: self.frame });
        }
        let c = cache.get_mut(&i).unwrap();
        c.used = self.frame;
        &c.buf
    }

    /// A small picture of sheet `i`, `width_px` wide.
    pub fn thumbnail(&mut self, doc: &Document, i: usize, s: &RenderSettings, width_in: f32, width_px: u32) -> (wgpu::Texture, egui::TextureId) {
        let sheet = self.renderer.upload(build_sheet(&doc.pages[i], doc, s));
        let ppi = width_px as f32 / width_in.max(1.0);
        let (w, h) = displayed_size(&sheet.sheet, s.rotation, ppi);
        let tex = self.renderer.out_texture(w, h);
        self.renderer.render_into(&sheet, s, ppi, Region { x: 0, y: 0, w, h }, &tex);
        let tid = self.register(&tex);
        (tex, tid)
    }

    /// Sheet `i` as an image at `dpi` (for the clipboard).
    pub fn page_image(&mut self, doc: &Document, i: usize, s: &RenderSettings, dpi: u32) -> egui::ColorImage {
        let sheet = self.renderer.upload(build_sheet(&doc.pages[i], doc, s));
        let (w, h) = displayed_size(&sheet.sheet, s.rotation, dpi as f32);
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        self.renderer.render_bands(&sheet, s, dpi as f32, 512, |_, _, band| rgba.extend_from_slice(band));
        egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba)
    }
}
