use std::cell::RefCell;

use block2::{Block, RcBlock};
use eframe::egui;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject},
};
use objc2_foundation::{NSBundle, NSObject, NSString, ns_string};

struct State {
    ctx: egui::Context,
    install: RefCell<Option<RcBlock<dyn Fn()>>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "TtpqSparkleDelegate"]
    #[ivars = State]
    struct Delegate;

    impl Delegate {
        #[unsafe(method(updater:shouldPostponeRelaunchForUpdate:untilInvokingBlock:))]
        fn postpone(&self, _updater: &AnyObject, _item: &AnyObject, install: &Block<dyn Fn()>) -> bool {
            *self.ivars().install.borrow_mut() = Some(install.copy());
            self.ivars().ctx.request_repaint();
            true
        }
    }
);

struct Controller {
    object: Retained<AnyObject>,
    delegate: Retained<Delegate>,
    _framework: Retained<NSBundle>,
}

#[derive(Default)]
pub struct Updater {
    controller: Option<Controller>,
}

impl Updater {
    pub fn is_waiting(&self) -> bool {
        self.controller
            .as_ref()
            .is_some_and(|controller| controller.delegate.ivars().install.borrow().is_some())
    }
    pub fn check(&mut self, ctx: &egui::Context) -> Result<(), String> {
        if self.controller.is_none() {
            self.controller = Some(Self::load(ctx)?);
        }
        if let Some(controller) = &self.controller {
            // SAFETY: The loaded SPUStandardUpdaterController implements this action.
            unsafe {
                let _: () =
                    msg_send![&*controller.object, checkForUpdates: Option::<&AnyObject>::None];
            }
        }
        Ok(())
    }

    fn load(ctx: &egui::Context) -> Result<Controller, String> {
        let thread =
            MainThreadMarker::new().ok_or("Chỉ có thể mở trình cập nhật từ cửa sổ chính.")?;
        let app = NSBundle::mainBundle();
        if app
            .objectForInfoDictionaryKey(ns_string!("SUFeedURL"))
            .is_none()
            || app
                .objectForInfoDictionaryKey(ns_string!("SUPublicEDKey"))
                .is_none()
        {
            return Err("Bản này chưa được đóng gói với nguồn cập nhật Sparkle.".into());
        }
        let path = app
            .privateFrameworksPath()
            .ok_or("Không tìm thấy thư mục Frameworks.")?;
        let path = NSString::from_str(&format!("{path}/Sparkle.framework"));
        let framework =
            NSBundle::bundleWithPath(&path).ok_or("Không tìm thấy Sparkle.framework.")?;
        // SAFETY: Load the pinned framework located inside this application bundle.
        unsafe { framework.loadAndReturnError() }
            .map_err(|error| error.localizedDescription().to_string())?;
        let class =
            AnyClass::get(c"SPUStandardUpdaterController").ok_or("Sparkle thiếu updater.")?;
        let allocated = Delegate::alloc(thread).set_ivars(State {
            ctx: ctx.clone(),
            install: RefCell::new(None),
        });
        // SAFETY: Both objects are initialized on the main thread using their documented selectors.
        let delegate: Retained<Delegate> = unsafe { msg_send![super(allocated), init] };
        let object: Option<Retained<AnyObject>> = unsafe {
            let allocated: objc2::rc::Allocated<AnyObject> = msg_send![class, alloc];
            msg_send![allocated, initWithStartingUpdater: true, updaterDelegate: &*delegate, userDriverDelegate: Option::<&AnyObject>::None]
        };
        Ok(Controller {
            object: object.ok_or("Không khởi tạo được Sparkle.")?,
            delegate,
            _framework: framework,
        })
    }

    pub fn finish_if_ready(&self, blocker: Option<String>) -> Option<String> {
        let state = self.controller.as_ref()?.delegate.ivars();
        if state.install.borrow().is_none() {
            return None;
        }
        if blocker.is_some() {
            return blocker;
        }
        let install = state.install.borrow_mut().take();
        if let Some(install) = install {
            install.call(());
        }
        None
    }
}
