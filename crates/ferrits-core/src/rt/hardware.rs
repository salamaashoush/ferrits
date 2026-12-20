use super::{Flag, Rt, rt};

/// Tier-1 OS hardware syscall & dlopen helpers in `runtime/hardware.c` for
/// WebSerial, WebHID, WebMIDI (ALSA), WebUSB (libusb), and Web Bluetooth (BlueZ).
pub(super) static MEMBERS: &[Rt] = &[
    // WebSerial (POSIX termios + PTY loopback)
    rt("ts_hw_serial_list", "ptr", &[], Flag::NONE),
    rt("ts_hw_serial_open", "ptr", &["ptr", "double", "double", "double", "double", "double"], Flag::NONE),
    rt("ts_hw_serial_pty_open", "ptr", &["ptr"], Flag::NONE),
    rt("ts_hw_serial_read", "double", &["ptr", "ptr"], Flag::NONE),
    rt("ts_hw_serial_write", "double", &["ptr", "ptr"], Flag::NONE),
    rt("ts_hw_serial_signals_set", "i32", &["ptr", "double", "double"], Flag::NONE),
    rt("ts_hw_serial_signals_get", "double", &["ptr"], Flag::NONE),
    rt("ts_hw_serial_close", "void", &["ptr"], Flag::NONE),
    // WebHID (Linux hidraw)
    rt("ts_hw_hid_list", "ptr", &[], Flag::NONE),
    rt("ts_hw_hid_sysfs_descriptor", "ptr", &["ptr"], Flag::NONE),
    rt("ts_hw_hid_open", "ptr", &["ptr"], Flag::NONE),
    rt("ts_hw_hid_descriptor", "ptr", &["ptr"], Flag::NONE),
    rt("ts_hw_hid_feature_send", "i32", &["ptr", "ptr"], Flag::NONE),
    rt("ts_hw_hid_feature_recv", "double", &["ptr", "double", "ptr"], Flag::NONE),
    // WebMIDI (ALSA RawMIDI + Sequencer via dlopen)
    rt("ts_hw_midi_list", "ptr", &[], Flag::NONE),
    rt("ts_hw_midi_open", "ptr", &["ptr", "i32"], Flag::NONE),
    rt("ts_hw_midi_read", "double", &["ptr", "ptr"], Flag::NONE),
    rt("ts_hw_midi_write", "double", &["ptr", "ptr"], Flag::NONE),
    rt("ts_hw_midi_close", "void", &["ptr"], Flag::NONE),
    // WebUSB (libusb-1.0 via dlopen)
    rt("ts_hw_usb_list", "ptr", &[], Flag::NONE),
    rt("ts_hw_usb_configs", "ptr", &["ptr"], Flag::NONE),
    rt("ts_hw_usb_open", "ptr", &["ptr"], Flag::NONE),
    rt("ts_hw_usb_ctl", "double", &["ptr", "double", "double", "double"], Flag::NONE),
    rt("ts_hw_usb_control", "double", &["ptr", "double", "double", "double", "double", "ptr"], Flag::NONE),
    rt("ts_hw_usb_transfer", "double", &["ptr", "double", "ptr", "i32"], Flag::NONE),
    rt("ts_hw_usb_close", "void", &["ptr"], Flag::NONE),
    // Web Bluetooth (BlueZ D-Bus via dlopen)
    rt("ts_hw_bt_available", "i32", &[], Flag::NONE),
    rt("ts_hw_bt_discover", "i32", &["i32"], Flag::NONE),
    rt("ts_hw_bt_devices", "ptr", &[], Flag::NONE),
    rt("ts_hw_bt_connect", "i32", &["ptr", "i32"], Flag::NONE),
    rt("ts_hw_bt_gatt_list", "ptr", &["ptr"], Flag::NONE),
    rt("ts_hw_bt_gatt_read", "double", &["ptr", "i32", "ptr"], Flag::NONE),
    rt("ts_hw_bt_gatt_write", "i32", &["ptr", "i32", "ptr", "i32"], Flag::NONE),
    rt("ts_hw_bt_gatt_notify", "i32", &["ptr", "i32"], Flag::NONE),
    rt("ts_hw_bt_gatt_poll", "double", &["ptr", "ptr"], Flag::NONE),
];
