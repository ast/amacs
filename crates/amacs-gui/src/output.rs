//! The two ways the window gets its picture: drawn on the CPU and copied
//! into memory shared with the compositor, or drawn by the GPU.

use amacs_gui::render::{Backend, Fonts, Frame, GlyphSource, Gpu, Rect, Renderer, Software};
use amacs_proto::{DrawOp, SubpixelOrder};
use anyhow::Result;
use smithay_client_toolkit::reexports::client::Connection;
use smithay_client_toolkit::reexports::client::protocol::wl_surface::WlSurface;
use smithay_client_toolkit::shm::Shm;

use crate::present::ShmPresenter;

/// Which of the two is to draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RendererKind {
    Cpu,
    Gpu,
}

impl RendererKind {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "cpu" => Some(Self::Cpu),
            "gpu" => Some(Self::Gpu),
            _ => None,
        }
    }
}

/// What draws: one of the two, behind what a renderer asks of either.
enum Drawing {
    Cpu(Software),
    Gpu(Box<Gpu>),
}

impl Backend for Drawing {
    fn resize(&mut self, width: u32, height: u32) {
        match self {
            Self::Cpu(software) => software.resize(width, height),
            Self::Gpu(gpu) => gpu.resize(width, height),
        }
    }

    fn forget_glyphs(&mut self) {
        match self {
            Self::Cpu(software) => software.forget_glyphs(),
            Self::Gpu(gpu) => gpu.forget_glyphs(),
        }
    }

    fn paint(&mut self, frame: &Frame, glyphs: &mut dyn GlyphSource) -> Option<Rect> {
        match self {
            Self::Cpu(software) => software.paint(frame, glyphs),
            Self::Gpu(gpu) => gpu.paint(frame, glyphs),
        }
    }
}

pub struct Output {
    renderer: Renderer<Drawing>,
    /// What shows the CPU's picture, made when the first one is to be shown.
    presenter: Option<ShmPresenter>,
    /// The order of subpixels that was asked for, which a GPU that cannot
    /// blend per subpixel does not get.
    subpixel: SubpixelOrder,
}

impl Output {
    /// The output of a kind. Where the GPU cannot be used, the CPU draws,
    /// and standard error says why. A "GPU" that is a program on the CPU,
    /// which is what a machine without one may offer, is used only when
    /// `asked`: when a person named the kind, and it is not only the
    /// default.
    pub fn new(
        kind: RendererKind,
        asked: bool,
        mut fonts: Fonts,
        connection: &Connection,
        surface: &WlSurface,
    ) -> Self {
        let subpixel = fonts.subpixel();
        let mut drawing = Drawing::Cpu(Software::default());
        if kind == RendererKind::Gpu {
            match Gpu::for_window(connection, surface) {
                Ok(gpu) if gpu.is_software() && !asked => {
                    eprintln!(
                        "amacs-gui: drawing on the CPU: the only GPU is {}, which is the CPU too",
                        gpu.adapter()
                    );
                }
                Ok(gpu) => {
                    eprintln!("amacs-gui: drawing with {}", gpu.adapter());
                    // A GPU that can not blend per subpixel gets glyphs drawn
                    // in grey: sharper than those for subpixels made grey.
                    if !gpu.draws_subpixels() {
                        fonts.set_subpixel(SubpixelOrder::None);
                    }
                    drawing = Drawing::Gpu(Box::new(gpu));
                }
                Err(error) => {
                    eprintln!("amacs-gui: drawing on the CPU: {error:#}");
                }
            }
        }
        Self {
            renderer: Renderer::with_backend(fonts, drawing),
            presenter: None,
            subpixel,
        }
    }

    pub fn apply(&mut self, ops: &[DrawOp]) -> bool {
        self.renderer.apply(ops)
    }

    pub fn cell_size(&self) -> (u32, u32) {
        self.renderer.cell_size()
    }

    pub fn grid_size(&self, width: u32, height: u32) -> (u16, u16) {
        self.renderer.grid_size(width, height)
    }

    /// A size that the GPU cannot make a picture of is drawn by the CPU,
    /// from then on.
    pub fn resize(&mut self, width: u32, height: u32) {
        if let Drawing::Gpu(gpu) = self.renderer.backend()
            && !gpu.fits(width, height)
        {
            self.draw_on_cpu(&format!(
                "a picture of {width} by {height} is more than the GPU makes"
            ));
        }
        self.renderer.resize(width, height);
    }

    /// Lets go of the GPU. The CPU draws the whole picture next: the
    /// frame is kept by the renderer, not by the GPU.
    fn draw_on_cpu(&mut self, why: &str) {
        eprintln!("amacs-gui: drawing on the CPU from now on: {why}");
        self.renderer
            .replace_backend(Drawing::Cpu(Software::default()));
        self.renderer.set_subpixel(self.subpixel);
    }

    pub fn set_font_size(&mut self, font_px: f32) {
        self.renderer.set_font_size(font_px);
    }

    /// Whether showing a picture also commits the surface, with whatever
    /// was asked of it before: a frame callback has then to be asked for
    /// before the picture is drawn, not after. So it is with the GPU, and
    /// it is no longer so once the GPU has failed and the CPU draws.
    pub fn commits(&self) -> bool {
        matches!(self.renderer.backend(), Drawing::Gpu(_))
    }

    /// Brings the surface's picture up to date. Returns whether there was
    /// anything new to show. For the CPU the surface is then ready to be
    /// committed; the GPU has committed it.
    ///
    /// A GPU that has failed, as when it is out of memory or gone after a
    /// suspend, is let go of, and the CPU draws from then on, the whole
    /// picture first: the frame is kept by the renderer, not by the GPU.
    pub fn show(&mut self, shm: &Shm, surface: &WlSurface) -> Result<bool> {
        // Asked before the painting, for what went wrong when the size
        // was set, and after it, for what went wrong in the painting.
        let mut damage = None;
        for painted in [false, true] {
            if let Drawing::Gpu(gpu) = self.renderer.backend()
                && let Some(why) = gpu.failure()
            {
                self.draw_on_cpu(&why);
                damage = self.renderer.paint();
                break;
            }
            if !painted {
                damage = self.renderer.paint();
            }
        }
        let Some(damage) = damage else {
            return Ok(false);
        };
        let Drawing::Cpu(software) = self.renderer.backend() else {
            return Ok(true);
        };
        // What was painted and cannot be shown is painted again the next
        // time, all of it: the renderer has it down as shown.
        let size = self.renderer.size();
        if self.presenter.is_none() {
            match ShmPresenter::new(shm, size) {
                Ok(presenter) => self.presenter = Some(presenter),
                Err(error) => {
                    self.renderer.repaint_all();
                    return Err(error);
                }
            }
        }
        let shown = self
            .presenter
            .as_mut()
            .is_some_and(|presenter| presenter.present(surface, size, software.pixels(), damage));
        if !shown {
            self.renderer.repaint_all();
        }
        Ok(shown)
    }
}
