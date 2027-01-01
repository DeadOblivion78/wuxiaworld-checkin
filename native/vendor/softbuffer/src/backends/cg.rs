//! Softbuffer implementation using Metal, or CoreGraphics on a Mac without it.
use crate::backend_interface::*;
use crate::error::InitError;
use crate::{Rect, SoftBufferError};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, ProtocolObject};
use objc2::{define_class, msg_send, AllocAnyThread, DefinedClass, MainThreadMarker, Message};
use objc2_core_foundation::{CFRetained, CGPoint, CGSize};
use objc2_core_graphics::{
    kCGColorSpaceSRGB, CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage, CGImageAlphaInfo,
    CGImageByteOrderInfo, CGImageComponentInfo, CGImagePixelFormatInfo,
};
use objc2_foundation::{
    ns_string, NSDictionary, NSKeyValueChangeKey, NSKeyValueChangeNewKey,
    NSKeyValueObservingOptions, NSNumber, NSObject, NSObjectNSKeyValueObserverRegistration,
    NSString, NSValue,
};
use objc2_metal::{
    MTLBlitCommandEncoder, MTLBuffer, MTLCommandBuffer, MTLCommandEncoder, MTLCommandQueue, MTLCreateSystemDefaultDevice,
    MTLDevice, MTLDrawable, MTLOrigin, MTLPixelFormat, MTLResourceOptions, MTLSize,
};
use objc2_quartz_core::{kCAGravityTopLeft, CALayer, CAMetalDrawable, CAMetalLayer, CATransaction};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawWindowHandle};

use std::ffi::c_void;
use std::marker::PhantomData;
use std::num::NonZeroU32;
use std::ops::Deref;
use std::ptr::{self, NonNull};
use std::sync::Mutex;
use std::time::{Duration, Instant};

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "SoftbufferObserver"]
    #[ivars = SendCALayer]
    #[derive(Debug)]
    struct Observer;

    /// NSKeyValueObserving
    impl Observer {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe_value(
            &self,
            key_path: Option<&NSString>,
            _object: Option<&AnyObject>,
            change: Option<&NSDictionary<NSKeyValueChangeKey, AnyObject>>,
            _context: *mut c_void,
        ) {
            self.update(key_path, change);
        }
    }
);

impl Observer {
    fn new(layer: &CALayer) -> Retained<Self> {
        let this = Self::alloc().set_ivars(SendCALayer(layer.retain()));
        unsafe { msg_send![super(this), init] }
    }

    fn update(
        &self,
        key_path: Option<&NSString>,
        change: Option<&NSDictionary<NSKeyValueChangeKey, AnyObject>>,
    ) {
        let layer = self.ivars();

        let change =
            change.expect("requested a change dictionary in `addObserver`, but none was provided");
        let new = change
            .objectForKey(unsafe { NSKeyValueChangeNewKey })
            .expect("requested change dictionary did not contain `NSKeyValueChangeNewKey`");

        // NOTE: Setting these values usually causes a quarter second animation to occur, which is
        // undesirable.
        //
        // However, since we're setting them inside an observer, there already is a transaction
        // ongoing, and as such we don't need to wrap this in a `CATransaction` ourselves.

        if key_path == Some(ns_string!("contentsScale")) {
            let new = new.downcast::<NSNumber>().unwrap();
            let scale_factor = new.as_cgfloat();

            // Set the scale factor of the layer to match the root layer when it changes (e.g. if
            // moved to a different monitor, or monitor settings changed).
            layer.setContentsScale(scale_factor);
        } else if key_path == Some(ns_string!("bounds")) {
            let new = new.downcast::<NSValue>().unwrap();
            let bounds = new.get_rect().expect("new bounds value was not CGRect");

            // Set `bounds` and `position` so that the new layer is inside the superlayer.
            //
            // This differs from just setting the `bounds`, as it also takes into account any
            // translation that the superlayer may have that we'd want to preserve.
            layer.setFrame(bounds);
        } else {
            panic!("unknown observed keypath {key_path:?}");
        }
    }
}

/// Wuxiaworld Check In: for the scroll benchmark, when each frame was begun,
/// drawn and handed over. Nothing is kept unless it asks.
pub static FRAMES: Mutex<Option<Vec<(Instant, Instant, Instant)>>> = Mutex::new(None);

/// Wuxiaworld Check In: shows the window through Metal. What is drawn stays in
/// one buffer the processor and the graphics chip share, so only what changed
/// has to be drawn again, and the chip copies it to the picture that's next.
#[derive(Debug)]
struct Gpu {
    layer: Retained<CAMetalLayer>,
    device: Retained<ProtocolObject<dyn MTLDevice>>,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    /// The copy made last. Nothing may be drawn before it's done.
    copying: Option<Retained<ProtocolObject<dyn MTLCommandBuffer>>>,
    /// When much of the window last changed, and when it last did twice in a row.
    changed: Option<Instant>,
    moving: Option<Instant>,
}

// SAFETY: used by the one thread that has the surface; a surface can move to
// another thread, but not be used from two. Metal's objects allow that, and for
// the layer see `SendCALayer`.
unsafe impl Send for Gpu {}

impl Gpu {
    /// None on a Mac without Metal.
    fn new() -> Option<Self> {
        let device = MTLCreateSystemDefaultDevice()?;
        let queue = device.newCommandQueue()?;
        let layer = CAMetalLayer::new();
        layer.setDevice(Some(&device));
        layer.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
        // Its pictures are copied to, not rendered to.
        layer.setFramebufferOnly(false);
        // Nothing shines through the window.
        layer.setOpaque(true);
        // A new size and the picture of that size are shown together.
        layer.setPresentsWithTransaction(true);
        // Its numbers mean what they mean everywhere else. Without this a
        // screen with more colors, as a MacBook's, shows them stronger.
        layer.setColorspace(srgb().as_deref());
        Some(Self { layer, device, queue, copying: None, changed: None, moving: None })
    }

    /// Waits until the last copy is made: far less than a picture's time.
    fn finish(&mut self) {
        if let Some(c) = self.copying.take() {
            c.waitUntilCompleted();
        }
    }

    /// How many pictures of the window there are: the one on the screen, the
    /// next, and a third one while the window scrolls, as that's smoother. Each
    /// takes as much memory as the window is big, so the third goes once it's
    /// still. The app draws its countdown every second, which is soon enough.
    fn pictures(&mut self, much: bool) {
        let now = Instant::now();
        let within = |t: Option<Instant>, ms: u64| t.is_some_and(|t| now.duration_since(t) < Duration::from_millis(ms));
        if much {
            if within(self.changed, 250) {
                self.moving = Some(now);
            }
            self.changed = Some(now);
        }
        let n = if within(self.moving, 1000) { 3 } else { 2 };
        if self.layer.maximumDrawableCount() != n {
            self.layer.setMaximumDrawableCount(n);
        }
    }

    fn show(&mut self, from: &ProtocolObject<dyn MTLBuffer>, width: usize, height: usize) -> Result<(), &'static str> {
        let size = CGSize::new(width as f64, height as f64);
        if self.layer.drawableSize() != size {
            self.layer.setDrawableSize(size);
        }
        let next = self.layer.nextDrawable().ok_or("no picture to draw in")?;
        let to = next.texture();
        let commands = self.queue.commandBuffer().ok_or("no command buffer")?;
        let copy = commands.blitCommandEncoder().ok_or("no command encoder")?;
        // The layer may still hand out a picture of the size before.
        let size = MTLSize { width: width.min(to_width(&to)), height: height.min(to_height(&to)), depth: 1 };
        // SAFETY: the buffer holds `height` rows of `width` pixels, and the
        // part copied is inside it and the picture.
        unsafe {
            copy.copyFromBuffer_sourceOffset_sourceBytesPerRow_sourceBytesPerImage_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(
                from, 0, width * 4, width * height * 4, size, &to, 0, 0, MTLOrigin { x: 0, y: 0, z: 0 },
            );
        }
        copy.endEncoding();
        commands.commit();
        // As Apple asks with presentsWithTransaction.
        commands.waitUntilScheduled();
        next.present();
        self.copying = Some(commands);
        Ok(())
    }
}

fn to_width(t: &ProtocolObject<dyn objc2_metal::MTLTexture>) -> usize {
    objc2_metal::MTLTexture::width(t)
}
fn to_height(t: &ProtocolObject<dyn objc2_metal::MTLTexture>) -> usize {
    objc2_metal::MTLTexture::height(t)
}

fn srgb() -> Option<CFRetained<CGColorSpace>> {
    // SAFETY: Apple's own constant.
    CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
}

/// Where the window is drawn.
enum Memory {
    Shared(Retained<ProtocolObject<dyn MTLBuffer>>, usize),
    Plain(Vec<u32>),
}

// SAFETY: as for `Gpu`.
unsafe impl Send for Memory {}

impl std::fmt::Debug for Memory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Memory").field("pixels", &self.pixels().len()).finish()
    }
}

impl Memory {
    fn new(gpu: Option<&Gpu>, pixels: usize) -> Option<Self> {
        let Some(gpu) = gpu else { return Some(Self::Plain(vec![0; pixels])) };
        // Metal fills new memory with zeros.
        let b = gpu.device.newBufferWithLength_options(pixels * 4, MTLResourceOptions::StorageModeShared)?;
        Some(Self::Shared(b, pixels))
    }

    fn pixels(&self) -> &[u32] {
        match self {
            // SAFETY: that many pixels, in memory that lives as long as the buffer.
            Self::Shared(b, n) => unsafe { std::slice::from_raw_parts(b.contents().cast().as_ptr(), *n) },
            Self::Plain(v) => v,
        }
    }

    fn pixels_mut(&mut self) -> &mut [u32] {
        match self {
            // SAFETY: as above, and `buffer_mut` waits for the chip to be done with it.
            Self::Shared(b, n) => unsafe { std::slice::from_raw_parts_mut(b.contents().cast().as_ptr(), *n) },
            Self::Plain(v) => v,
        }
    }
}

#[derive(Debug)]
pub struct CGImpl<D, W> {
    /// Wuxiaworld Check In: None on a Mac without Metal.
    gpu: Option<Gpu>,
    /// Wuxiaworld Check In: what was drawn last, so only what changed has to
    /// be drawn again. None before the first time and after a resize.
    memory: Option<Memory>,
    /// Our layer.
    layer: SendCALayer,
    /// The layer that our layer was created from.
    ///
    /// Can also be retrieved from `layer.superlayer()`.
    root_layer: SendCALayer,
    observer: Retained<Observer>,
    /// The width of the underlying buffer.
    width: usize,
    /// The height of the underlying buffer.
    height: usize,
    window_handle: W,
    _display: PhantomData<D>,
}

impl<D, W> Drop for CGImpl<D, W> {
    fn drop(&mut self) {
        // SAFETY: Registered in `new`, must be removed before the observer is deallocated.
        unsafe {
            self.root_layer
                .removeObserver_forKeyPath(&self.observer, ns_string!("contentsScale"));
            self.root_layer
                .removeObserver_forKeyPath(&self.observer, ns_string!("bounds"));
        }
    }
}

impl<D: HasDisplayHandle, W: HasWindowHandle> SurfaceInterface<D, W> for CGImpl<D, W> {
    type Context = D;
    type Buffer<'a>
        = BufferImpl<'a, D, W>
    where
        Self: 'a;

    fn new(window_src: W, _display: &D) -> Result<Self, InitError<W>> {
        // `NSView`/`UIView` can only be accessed from the main thread.
        let _mtm = MainThreadMarker::new().ok_or(SoftBufferError::PlatformError(
            Some("can only access Core Graphics handles from the main thread".to_string()),
            None,
        ))?;

        let root_layer = match window_src.window_handle()?.as_raw() {
            RawWindowHandle::AppKit(handle) => {
                // SAFETY: The pointer came from `WindowHandle`, which ensures that the
                // `AppKitWindowHandle` contains a valid pointer to an `NSView`.
                //
                // We use `NSObject` here to avoid importing `objc2-app-kit`.
                let view: &NSObject = unsafe { handle.ns_view.cast().as_ref() };

                // Force the view to become layer backed
                let _: () = unsafe { msg_send![view, setWantsLayer: Bool::YES] };

                // SAFETY: `-[NSView layer]` returns an optional `CALayer`
                let layer: Option<Retained<CALayer>> = unsafe { msg_send![view, layer] };
                layer.expect("failed making the view layer-backed")
            }
            RawWindowHandle::UiKit(handle) => {
                // SAFETY: The pointer came from `WindowHandle`, which ensures that the
                // `UiKitWindowHandle` contains a valid pointer to an `UIView`.
                //
                // We use `NSObject` here to avoid importing `objc2-ui-kit`.
                let view: &NSObject = unsafe { handle.ui_view.cast().as_ref() };

                // SAFETY: `-[UIView layer]` returns `CALayer`
                let layer: Retained<CALayer> = unsafe { msg_send![view, layer] };
                layer
            }
            _ => return Err(InitError::Unsupported(window_src)),
        };

        // Add a sublayer, to avoid interfering with the root layer, since setting the contents of
        // e.g. a view-controlled layer is brittle.
        let gpu = Gpu::new();
        let layer = match &gpu {
            Some(g) => Retained::into_super(g.layer.clone()),
            None => CALayer::new(),
        };
        root_layer.addSublayer(&layer);

        // Set the anchor point and geometry. Softbuffer's uses a coordinate system with the origin
        // in the top-left corner.
        //
        // NOTE: This doesn't really matter unless we start modifying the `position` of our layer
        // ourselves, but it's nice to have in place.
        layer.setAnchorPoint(CGPoint::new(0.0, 0.0));
        layer.setGeometryFlipped(true);

        // Do not use auto-resizing mask.
        //
        // This is done to work around a bug in macOS 14 and above, where views using auto layout
        // may end up setting fractional values as the bounds, and that in turn doesn't propagate
        // properly through the auto-resizing mask and with contents gravity.
        //
        // Instead, we keep the bounds of the layer in sync with the root layer using an observer,
        // see below.
        //
        // layer.setAutoresizingMask(kCALayerHeightSizable | kCALayerWidthSizable);

        let observer = Observer::new(&layer);
        // Observe changes to the root layer's bounds and scale factor, and apply them to our layer.
        //
        // The previous implementation updated the scale factor inside `resize`, but this works
        // poorly with transactions, and is generally inefficient. Instead, we update the scale
        // factor only when needed because the super layer's scale factor changed.
        //
        // Note that inherent in this is an explicit design decision: We control the `bounds` and
        // `contentsScale` of the layer directly, and instead let the `resize` call that the user
        // controls only be the size of the underlying buffer.
        //
        // SAFETY: Observer deregistered in `Drop` before the observer object is deallocated.
        unsafe {
            root_layer.addObserver_forKeyPath_options_context(
                &observer,
                ns_string!("contentsScale"),
                NSKeyValueObservingOptions::New | NSKeyValueObservingOptions::Initial,
                ptr::null_mut(),
            );
            root_layer.addObserver_forKeyPath_options_context(
                &observer,
                ns_string!("bounds"),
                NSKeyValueObservingOptions::New | NSKeyValueObservingOptions::Initial,
                ptr::null_mut(),
            );
        }

        // Set the content so that it is placed in the top-left corner if it does not have the same
        // size as the surface itself.
        //
        // TODO(madsmtm): Consider changing this to `kCAGravityResize` to stretch the content if
        // resized to something that doesn't fit, see #177.
        layer.setContentsGravity(unsafe { kCAGravityTopLeft });

        // Grab initial width and height from the layer (whose properties have just been initialized
        // by the observer using `NSKeyValueObservingOptionInitial`).
        let size = layer.bounds().size;
        let scale_factor = layer.contentsScale();
        let width = (size.width * scale_factor) as usize;
        let height = (size.height * scale_factor) as usize;

        Ok(Self {
            gpu,
            memory: None,
            layer: SendCALayer(layer),
            root_layer: SendCALayer(root_layer),
            observer,
            width,
            height,
            _display: PhantomData,
            window_handle: window_src,
        })
    }

    #[inline]
    fn window(&self) -> &W {
        &self.window_handle
    }

    fn resize(&mut self, width: NonZeroU32, height: NonZeroU32) -> Result<(), SoftBufferError> {
        let new = (width.get() as usize, height.get() as usize);
        if new != (self.width, self.height) {
            self.memory = None;
        }
        (self.width, self.height) = new;
        Ok(())
    }

    fn buffer_mut(&mut self) -> Result<BufferImpl<'_, D, W>, SoftBufferError> {
        if let Some(g) = &mut self.gpu {
            g.finish();
        }
        let kept = self.memory.is_some();
        if !kept {
            self.memory = Memory::new(self.gpu.as_ref(), self.width * self.height);
        }
        if self.memory.is_none() {
            return Err(failed("no memory for the window"));
        }
        Ok(BufferImpl { age: kept as u8, begun: Instant::now(), imp: self })
    }
}

fn failed(why: &str) -> SoftBufferError {
    SoftBufferError::PlatformError(Some(why.into()), None)
}

#[derive(Debug)]
pub struct BufferImpl<'a, D, W> {
    imp: &'a mut CGImpl<D, W>,
    age: u8,
    begun: Instant,
}

impl<D: HasDisplayHandle, W: HasWindowHandle> BufferInterface for BufferImpl<'_, D, W> {
    fn width(&self) -> NonZeroU32 {
        NonZeroU32::new(self.imp.width as u32).unwrap()
    }

    fn height(&self) -> NonZeroU32 {
        NonZeroU32::new(self.imp.height as u32).unwrap()
    }

    #[inline]
    fn pixels(&self) -> &[u32] {
        self.imp.memory.as_ref().map_or(&[], Memory::pixels)
    }

    #[inline]
    fn pixels_mut(&mut self) -> &mut [u32] {
        self.imp.memory.as_mut().map_or(&mut [], Memory::pixels_mut)
    }

    fn age(&self) -> u8 {
        self.age
    }

    fn present(self) -> Result<(), SoftBufferError> {
        self.present_with_damage(&[])
    }

    fn present_with_damage(self, damage: &[Rect]) -> Result<(), SoftBufferError> {
        let mut this = self;
        let (begun, drawn) = (this.begun, Instant::now());
        let changed: usize = damage.iter().map(|r| r.width.get() as usize * r.height.get() as usize).sum();
        let much = changed * 8 > this.imp.width * this.imp.height;
        if let Some(g) = &mut this.imp.gpu {
            g.pictures(much);
        }
        let done = this.show();
        if let Some(f) = FRAMES.lock().unwrap().as_mut() {
            f.push((begun, drawn, Instant::now()));
        }
        done
    }
}

impl<D: HasDisplayHandle, W: HasWindowHandle> BufferImpl<'_, D, W> {
    fn show(&mut self) -> Result<(), SoftBufferError> {
        let (width, height) = (self.imp.width, self.imp.height);
        CATransaction::begin();
        // Without this every frame would fade in.
        CATransaction::setDisableActions(true);
        let done = match (&mut self.imp.gpu, &self.imp.memory) {
            (Some(g), Some(Memory::Shared(from, _))) => g.show(from, width, height).map_err(failed),
            (_, Some(from)) => picture(from.pixels(), width, height).map(|i| {
                // SAFETY: a CGImage is what `contents` is for.
                unsafe { self.imp.layer.setContents(Some(i.as_ref())) };
            }),
            (_, None) => Err(failed("nothing drawn")),
        };
        CATransaction::commit();
        done
    }
}

/// Wuxiaworld Check In: for a Mac without Metal, as softbuffer does it, but
/// from a copy: what was drawn is needed again.
fn picture(pixels: &[u32], width: usize, height: usize) -> Result<CFRetained<CGImage>, SoftBufferError> {
    unsafe extern "C-unwind" fn release(_info: *mut c_void, data: NonNull<c_void>, size: usize) {
        // SAFETY: the slice boxed below.
        drop(unsafe { Box::from_raw(ptr::slice_from_raw_parts_mut(data.cast::<u32>().as_ptr(), size / 4)) });
    }
    let data: Box<[u32]> = pixels.into();
    let size = data.len() * 4;
    let data: *mut c_void = Box::into_raw(data).cast();
    // SAFETY: `release` frees the data, of this size, once it's no longer used.
    let provider = unsafe { CGDataProvider::with_data(ptr::null_mut(), data, size, Some(release)) };
    let how = CGBitmapInfo(
        CGImageAlphaInfo::NoneSkipFirst.0
            | CGImageComponentInfo::Integer.0
            | CGImageByteOrderInfo::Order32Little.0
            | CGImagePixelFormatInfo::Packed.0,
    );
    // SAFETY: the data is `height` rows of `width` pixels of this kind.
    let image = unsafe {
        CGImage::new(
            width,
            height,
            8,
            32,
            width * 4,
            srgb().as_deref(),
            how,
            provider.as_deref(),
            ptr::null(),
            false,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
    };
    image.ok_or_else(|| failed("no picture of the window"))
}

#[derive(Debug)]
struct SendCALayer(Retained<CALayer>);

// SAFETY: CALayer is dubiously thread safe, like most things in Core Animation.
// But since we make sure to do our changes within a CATransaction, it is
// _probably_ fine for us to use CALayer from different threads.
//
// See also:
// https://developer.apple.com/documentation/quartzcore/catransaction/1448267-lock?language=objc
// https://stackoverflow.com/questions/76250226/how-to-render-content-of-calayer-on-a-background-thread
unsafe impl Send for SendCALayer {}
// SAFETY: Same as above.
unsafe impl Sync for SendCALayer {}

impl Deref for SendCALayer {
    type Target = CALayer;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
