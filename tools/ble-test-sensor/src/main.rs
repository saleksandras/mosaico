//! A temporary macOS Heart Rate Service peripheral for testing Mosaic's central.
//! All CoreBluetooth delegate calls run on the main queue. No watch is accessed.
use objc2::{
    DefinedClass, MainThreadOnly, class, define_class, msg_send,
    rc::{Allocated, Retained, autoreleasepool},
    runtime::AnyObject,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSData, NSDate, NSDictionary, NSError, NSObject, NSObjectProtocol,
    NSRunLoop, NSString, ns_string,
};
use std::{
    cell::{Cell, RefCell},
    time::{Duration, Instant},
};

#[link(name = "CoreBluetooth", kind = "framework")]
unsafe extern "C" {
    static CBAdvertisementDataLocalNameKey: &'static NSString;
    static CBAdvertisementDataServiceUUIDsKey: &'static NSString;
}

fn packet(second: u64) -> [u8; 2] {
    // Flags 0 means an 8-bit BPM with no optional fields.
    [0, if second % 10 < 5 { 72 } else { 96 }]
}

fn uuid(text: &NSString) -> Retained<AnyObject> {
    unsafe { msg_send![class!(CBUUID), UUIDWithString: text] }
}

fn heart_rate_service() -> (Retained<AnyObject>, Retained<AnyObject>) {
    // Signatures and property bits from CBCharacteristic.h and CBService.h.
    // CoreBluetooth creates the notification configuration descriptor itself.
    unsafe {
        let chr: Allocated<AnyObject> = msg_send![class!(CBMutableCharacteristic), alloc];
        let measurement: Retained<AnyObject> = msg_send![chr,
            initWithType: &*uuid(ns_string!("2A37")),
            properties: 0x10usize,
            value: None::<&NSData>,
            permissions: 0usize
        ];
        let svc: Allocated<AnyObject> = msg_send![class!(CBMutableService), alloc];
        let service: Retained<AnyObject> = msg_send![svc,
            initWithType: &*uuid(ns_string!("180D")), primary: true
        ];
        let chars = NSArray::from_slice(&[&*measurement]);
        let _: () = msg_send![&service, setCharacteristics: &*chars];
        (service, measurement)
    }
}

fn advertisement() -> Retained<NSDictionary<NSString, AnyObject>> {
    let services = NSArray::from_retained_slice(&[uuid(ns_string!("180D"))]);
    unsafe {
        NSDictionary::from_slices(
            &[
                CBAdvertisementDataLocalNameKey,
                CBAdvertisementDataServiceUUIDsKey,
            ],
            &[ns_string!("HR Test").as_ref(), (*services).as_ref()],
        )
    }
}

#[derive(Default)]
struct State {
    measurement: RefCell<Option<Retained<AnyObject>>>,
    subscribed: Cell<usize>,
    ready: Cell<bool>,
    advertising: Cell<bool>,
}

define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = State]
    struct Sensor;

    unsafe impl NSObjectProtocol for Sensor {}

    // These selectors implement CBPeripheralManagerDelegate. The manager
    // retains its services, but holds only a weak reference to this delegate.
    impl Sensor {
        #[unsafe(method(peripheralManagerDidUpdateState:))]
        fn changed(&self, manager: &AnyObject) {
            let state: isize = unsafe { msg_send![manager, state] };
            let data = self.ivars();
            data.subscribed.set(0);
            data.advertising.set(false);
            data.ready.set(true);
            data.measurement.take();
            match state {
                0 | 1 => println!("Waiting for Bluetooth…"),
                2 => stop("CoreBluetooth reported BLE advertising as unsupported in this session. Try running from macOS Terminal with Bluetooth enabled."),
                3 => stop("Allow Bluetooth access in System Settings → Privacy & Security → Bluetooth."),
                4 => println!("Turn on Bluetooth on your Mac."),
                5 => {
                    let (service, measurement) = heart_rate_service();
                    data.measurement.replace(Some(measurement));
                    unsafe {
                        let _: () = msg_send![manager, addService: &*service];
                    }
                }
                _ => stop("Unexpected Bluetooth state."),
            }
        }

        #[unsafe(method(peripheralManager:didAddService:error:))]
        fn added(&self, manager: &AnyObject, _service: &AnyObject, error: Option<&NSError>) {
            if let Some(error) = error {
                stop(&format!("Cannot publish the Heart Rate service. {error}"));
            }
            unsafe {
                let _: () = msg_send![manager, startAdvertising: &*advertisement()];
            }
        }

        #[unsafe(method(peripheralManagerDidStartAdvertising:error:))]
        fn started(&self, _manager: &AnyObject, error: Option<&NSError>) {
            if let Some(error) = error {
                stop(&format!("Cannot advertise. {error}"));
            }
            self.ivars().advertising.set(true);
            println!("Advertising HR Test. On Mosaic, tap Scan again and select this Mac.");
        }

        #[unsafe(method(peripheralManager:central:didSubscribeToCharacteristic:))]
        fn subscribed(&self, _manager: &AnyObject, _central: &AnyObject, _chr: &AnyObject) {
            let count = &self.ivars().subscribed;
            count.set(count.get() + 1);
            println!("A receiver subscribed. Expect 72 and 96 BPM alternating every five seconds.");
        }

        #[unsafe(method(peripheralManager:central:didUnsubscribeFromCharacteristic:))]
        fn left(&self, _manager: &AnyObject, _central: &AnyObject, _chr: &AnyObject) {
            let count = &self.ivars().subscribed;
            count.set(count.get().saturating_sub(1));
            println!("A receiver unsubscribed.");
        }

        #[unsafe(method(peripheralManagerIsReadyToUpdateSubscribers:))]
        fn ready(&self, _manager: &AnyObject) {
            self.ivars().ready.set(true);
        }
    }
);

fn stop(reason: &str) -> ! {
    eprintln!("{reason}");
    std::process::exit(1)
}

fn main() {
    println!("Synthetic BLE sensor only. Stops after three minutes or with Ctrl-C.");
    let mtm = MainThreadMarker::new().expect("Run on the main thread");
    let delegate: Retained<Sensor> = unsafe {
        let obj = Sensor::alloc(mtm).set_ivars(State::default());
        msg_send![super(obj), init]
    };
    let manager: Retained<AnyObject> = unsafe {
        let obj: Allocated<AnyObject> = msg_send![class!(CBPeripheralManager), alloc];
        msg_send![obj, initWithDelegate: &*delegate, queue: None::<&AnyObject>]
    };
    let run_loop = NSRunLoop::currentRunLoop();
    let start = Instant::now();
    let state = delegate.ivars();
    let mut second = 0;
    while start.elapsed() < Duration::from_secs(180) {
        autoreleasepool(|_| {
            run_loop.runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(1.0));
            if state.subscribed.get() == 0 || !state.ready.get() {
                return;
            }
            if let Some(chr) = state.measurement.borrow().as_ref() {
                let sample = packet(second);
                let accepted: bool = unsafe {
                    msg_send![&manager, updateValue: &*NSData::with_bytes(&sample),
                        forCharacteristic: &**chr, onSubscribedCentrals: None::<&NSArray<AnyObject>>]
                };
                state.ready.set(accepted);
                if accepted {
                    if second % 5 == 0 {
                        println!("Queued {} BPM", sample[1]);
                    }
                    second += 1;
                }
            }
        });
    }
    if state.advertising.get() {
        unsafe {
            let _: () = msg_send![&manager, stopAdvertising];
            let _: () = msg_send![&manager, removeAllServices];
        }
    }
    println!("Test finished after {second} synthetic notifications were queued.");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_two_distinct_five_second_levels() {
        for i in 0..20 {
            assert_eq!(packet(i), [0, [72, 96, 72, 96][i as usize / 5]]);
        }
    }

    #[test]
    fn constructs_the_advertised_service_and_notification_without_starting_a_radio() {
        autoreleasepool(|_| {
            let (service, measurement) = heart_rate_service();
            let adv = advertisement();
            unsafe {
                let id: Retained<AnyObject> = msg_send![&service, UUID];
                let ids = adv
                    .objectForKey(CBAdvertisementDataServiceUUIDsKey)
                    .unwrap();
                let advertised: bool = msg_send![&ids, containsObject: &*id];
                assert!(advertised);
                let chars: Retained<NSArray<AnyObject>> = msg_send![&service, characteristics];
                assert!(chars.containsObject(&measurement));
                let properties: usize = msg_send![&measurement, properties];
                assert_eq!(properties, 0x10);
                let id: Retained<AnyObject> = msg_send![&measurement, UUID];
                let expected: bool = msg_send![&id, isEqual: &*uuid(ns_string!("2A37"))];
                assert!(expected);
            }
        });
    }
}
