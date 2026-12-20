use super::*;

members! {
    "ferrits:hardware/raw" {
        // WebSerial
        fn serialList() -> [Str] = Lower::Rt("ts_hw_serial_list", &[]);
        fn serialOpen(Str, Num, Num, Num, Num, Num) -> (Null<MediaValue>) =
            Lower::Rt("ts_hw_serial_open", &[At(0), At(1), At(2), At(3), At(4), At(5)]);
        fn serialPtyOpen([Str]) -> (Null<MediaValue>) =
            Lower::Rt("ts_hw_serial_pty_open", &[At(0)]);
        fn serialRead(MediaValue, (Prim<U8>)) -> Num =
            Lower::Rt("ts_hw_serial_read", &[At(0), At(1)]);
        fn serialWrite(MediaValue, (Prim<U8>)) -> Num =
            Lower::Rt("ts_hw_serial_write", &[At(0), At(1)]);
        fn serialSignalsSet(MediaValue, Num, Num) -> Bool =
            Lower::Rt("ts_hw_serial_signals_set", &[At(0), At(1), At(2)]);
        fn serialSignalsGet(MediaValue) -> Num =
            Lower::Rt("ts_hw_serial_signals_get", &[At(0)]);
        fn serialClose(MediaValue) -> Void =
            Lower::Rt("ts_hw_serial_close", &[At(0)]);

        // WebHID (read/write/close share FdHandle with serial)
        fn hidList() -> [Str] = Lower::Rt("ts_hw_hid_list", &[]);
        fn hidSysfsDescriptor(Str) -> (Prim<U8>) =
            Lower::Rt("ts_hw_hid_sysfs_descriptor", &[At(0)]);
        fn hidOpen(Str) -> (Null<MediaValue>) = Lower::Rt("ts_hw_hid_open", &[At(0)]);
        fn hidDescriptor(MediaValue) -> (Prim<U8>) = Lower::Rt("ts_hw_hid_descriptor", &[At(0)]);
        fn hidFeatureSend(MediaValue, (Prim<U8>)) -> Bool =
            Lower::Rt("ts_hw_hid_feature_send", &[At(0), At(1)]);
        fn hidFeatureRecv(MediaValue, Num, (Prim<U8>)) -> Num =
            Lower::Rt("ts_hw_hid_feature_recv", &[At(0), At(1), At(2)]);

        // WebMIDI
        fn midiList() -> [Str] = Lower::Rt("ts_hw_midi_list", &[]);
        fn midiOpen(Str, Bool) -> (Null<MediaValue>) =
            Lower::Rt("ts_hw_midi_open", &[At(0), At(1)]);
        fn midiRead(MediaValue, (Prim<U8>)) -> Num =
            Lower::Rt("ts_hw_midi_read", &[At(0), At(1)]);
        fn midiWrite(MediaValue, (Prim<U8>)) -> Num =
            Lower::Rt("ts_hw_midi_write", &[At(0), At(1)]);
        fn midiClose(MediaValue) -> Void = Lower::Rt("ts_hw_midi_close", &[At(0)]);

        // WebUSB
        fn usbList() -> [Str] = Lower::Rt("ts_hw_usb_list", &[]);
        fn usbConfigs(Str) -> [Str] = Lower::Rt("ts_hw_usb_configs", &[At(0)]);
        fn usbOpen(Str) -> (Null<MediaValue>) = Lower::Rt("ts_hw_usb_open", &[At(0)]);
        fn usbCtl(MediaValue, Num, Num, Num) -> Num =
            Lower::Rt("ts_hw_usb_ctl", &[At(0), At(1), At(2), At(3)]);
        fn usbControl(MediaValue, Num, Num, Num, Num, (Prim<U8>)) -> Num =
            Lower::Rt("ts_hw_usb_control", &[At(0), At(1), At(2), At(3), At(4), At(5)]);
        fn usbTransfer(MediaValue, Num, (Prim<U8>), Bool) -> Num =
            Lower::Rt("ts_hw_usb_transfer", &[At(0), At(1), At(2), At(3)]);
        fn usbClose(MediaValue) -> Void = Lower::Rt("ts_hw_usb_close", &[At(0)]);

        // Web Bluetooth
        fn btAvailable() -> Bool = Lower::Rt("ts_hw_bt_available", &[]);
        fn btDiscover(Bool) -> Bool = Lower::Rt("ts_hw_bt_discover", &[At(0)]);
        fn btDevices() -> [Str] = Lower::Rt("ts_hw_bt_devices", &[]);
        fn btConnect(Str, Bool) -> Bool = Lower::Rt("ts_hw_bt_connect", &[At(0), At(1)]);
        fn btGattList(Str) -> [Str] = Lower::Rt("ts_hw_bt_gatt_list", &[At(0)]);
        fn btGattRead(Str, Bool, (Prim<U8>)) -> Num =
            Lower::Rt("ts_hw_bt_gatt_read", &[At(0), At(1), At(2)]);
        fn btGattWrite(Str, Bool, (Prim<U8>), Bool) -> Bool =
            Lower::Rt("ts_hw_bt_gatt_write", &[At(0), At(1), At(2), At(3)]);
        fn btGattNotify(Str, Bool) -> Bool =
            Lower::Rt("ts_hw_bt_gatt_notify", &[At(0), At(1)]);
        fn btGattPoll(Str, (Prim<U8>)) -> Num =
            Lower::Rt("ts_hw_bt_gatt_poll", &[At(0), At(1)]);
    }
}
