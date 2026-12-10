//! The selections through the data-control protocol (`ext-data-control-v1`),
//! where the compositor has it.
//!
//! It is the protocol for programs that keep the clipboard for others: it
//! sets and watches the clipboard and the primary selection whether or not
//! the window has the keyboard, and says when one is emptied. The data
//! device, which is all that some compositors have, does neither: it is
//! for the window that the keys go to. What is done with what is read and
//! what is served is the same for both, in [`crate::clipboard`].

use std::os::fd::{AsFd, OwnedFd};
use std::sync::Mutex;

use smithay_client_toolkit::dispatch2::Dispatch2;
use smithay_client_toolkit::reexports::client::globals::GlobalList;
use smithay_client_toolkit::reexports::client::protocol::wl_seat::WlSeat;
use smithay_client_toolkit::reexports::client::{
    Connection as WaylandConnection, Proxy, QueueHandle, event_created_child,
};
use smithay_client_toolkit::reexports::protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1::{self, ExtDataControlDeviceV1},
    ext_data_control_manager_v1::ExtDataControlManagerV1,
    ext_data_control_offer_v1::{self, ExtDataControlOfferV1},
    ext_data_control_source_v1::{self, ExtDataControlSourceV1},
};

use super::App;
use crate::clipboard::{Offered, Which, served};

/// The compositor's data control, and the device of the seat once there is
/// one.
pub struct DataControl {
    manager: ExtDataControlManagerV1,
    device: Option<ExtDataControlDeviceV1>,
    /// What each selection is offered as now, kept so as to let go of it
    /// when another takes its place.
    offers: [Option<ExtDataControlOfferV1>; 2],
}

/// A source of ours, which is let go of when it is dropped.
pub struct ControlSource(ExtDataControlSourceV1);

impl ControlSource {
    pub fn is(&self, source: &ExtDataControlSourceV1) -> bool {
        self.0 == *source
    }
}

impl Drop for ControlSource {
    fn drop(&mut self) {
        self.0.destroy();
    }
}

/// What goes with the manager and the device: nothing.
pub struct NoData;

/// What goes with an offer: the types that it has said so far.
#[derive(Default)]
pub struct OfferTypes(Mutex<Vec<String>>);

impl OfferTypes {
    fn get(&self) -> Vec<String> {
        // A panic elsewhere does not make the types wrong.
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl Offered for ExtDataControlOfferV1 {
    fn types(&self) -> Vec<String> {
        self.data::<OfferTypes>()
            .map(OfferTypes::get)
            .unwrap_or_default()
    }

    fn pipe(&self, mime: &str) -> Option<OwnedFd> {
        let (reader, writer) = std::io::pipe().ok()?;
        // The compositor hands the end to write to on to the program that
        // holds the selection; ours is closed when this returns.
        self.receive(mime.to_owned(), writer.as_fd());
        Some(reader.into())
    }

    fn kept(&self) -> Box<dyn Offered> {
        Box::new(self.clone())
    }
}

impl DataControl {
    /// The data control of the compositor, if it has one.
    pub fn bind(globals: &GlobalList, qh: &QueueHandle<App>) -> Option<Self> {
        let manager = globals.bind(qh, 1..=1, NoData).ok()?;
        Some(Self {
            manager,
            device: None,
            offers: [None, None],
        })
    }

    /// Whether the selections go through here: once a seat has a device.
    pub fn is_ready(&self) -> bool {
        self.device.is_some()
    }

    /// Lets go of the device of the seat and of what it offered: the seat
    /// is gone, or the compositor says that the device is no longer ours.
    pub fn leave(&mut self) {
        if let Some(device) = self.device.take() {
            device.destroy();
        }
        for offer in &mut self.offers {
            if let Some(offer) = offer.take() {
                offer.destroy();
            }
        }
    }

    /// Takes the device of a seat, if there is none yet.
    pub fn seat(&mut self, seat: &WlSeat, qh: &QueueHandle<App>) {
        if self.device.is_none() {
            self.device = Some(self.manager.get_data_device(seat, qh, NoData));
        }
    }

    /// Makes a selection one of ours, offered as some types, or with `None`
    /// makes it hold nothing. Returns the source that the text is asked of.
    pub fn set<'a>(
        &self,
        which: Which,
        types: Option<impl Iterator<Item = &'a str>>,
        qh: &QueueHandle<App>,
    ) -> Option<ControlSource> {
        let device = self.device.as_ref()?;
        let source = types.map(|types| {
            let source = self.manager.create_data_source(qh, NoData);
            for mime in types {
                source.offer(mime.to_owned());
            }
            ControlSource(source)
        });
        let inner = source.as_ref().map(|source| &source.0);
        match which {
            Which::Clipboard => device.set_selection(inner),
            Which::Primary => device.set_primary_selection(inner),
        }
        source
    }
}

impl Drop for DataControl {
    fn drop(&mut self) {
        for offer in self.offers.iter().flatten() {
            offer.destroy();
        }
        if let Some(device) = &self.device {
            device.destroy();
        }
        self.manager.destroy();
    }
}

impl Dispatch2<ExtDataControlManagerV1, App> for NoData {
    fn event(
        &self,
        _: &mut App,
        _: &ExtDataControlManagerV1,
        _: <ExtDataControlManagerV1 as Proxy>::Event,
        _: &WaylandConnection,
        _: &QueueHandle<App>,
    ) {
        // The manager says nothing.
    }
}

impl Dispatch2<ExtDataControlDeviceV1, App> for NoData {
    fn event(
        &self,
        app: &mut App,
        _: &ExtDataControlDeviceV1,
        event: ext_data_control_device_v1::Event,
        _: &WaylandConnection,
        _: &QueueHandle<App>,
    ) {
        use ext_data_control_device_v1::Event;
        let (which, offer) = match event {
            // The types of the offer follow, and then which selection it is.
            Event::DataOffer { .. } => return,
            Event::Selection { id } => (Which::Clipboard, id),
            Event::PrimarySelection { id } => (Which::Primary, id),
            // The seat is gone, or the device is no longer ours.
            Event::Finished => {
                if let Some(control) = &mut app.data_control {
                    control.leave();
                }
                return;
            }
            _ => return,
        };
        app.read_selection(which, offer.as_ref().map(|offer| offer as _));
        if let Some(control) = &mut app.data_control
            && let Some(old) = std::mem::replace(&mut control.offers[which as usize], offer)
        {
            old.destroy();
        }
    }

    event_created_child!(App, ExtDataControlDeviceV1, [
        ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ExtDataControlOfferV1, OfferTypes::default()),
    ]);
}

impl Dispatch2<ExtDataControlOfferV1, App> for OfferTypes {
    fn event(
        &self,
        _: &mut App,
        _: &ExtDataControlOfferV1,
        event: ext_data_control_offer_v1::Event,
        _: &WaylandConnection,
        _: &QueueHandle<App>,
    ) {
        if let ext_data_control_offer_v1::Event::Offer { mime_type } = event {
            self.0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(mime_type);
        }
    }
}

impl Dispatch2<ExtDataControlSourceV1, App> for NoData {
    fn event(
        &self,
        app: &mut App,
        source: &ExtDataControlSourceV1,
        event: ext_data_control_source_v1::Event,
        _: &WaylandConnection,
        _: &QueueHandle<App>,
    ) {
        use ext_data_control_source_v1::Event;
        match event {
            Event::Send { mime_type, fd } => {
                if let Some(kept) = app.selections.kept_by_control(source) {
                    let bytes = served(kept, &mime_type);
                    app.transfers.write(fd, bytes);
                }
            }
            Event::Cancelled => app.selections.forget_control(source),
            _ => {}
        }
    }
}
