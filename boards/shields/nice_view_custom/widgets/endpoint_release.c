/*
 * A mouse button held when the output changes is let go on the output it was pressed on (#2093).
 * SPDX-License-Identifier: MIT
 *
 * ZMK v0.3.0's endpoints.c, on an output change (`&out`, USB coming or going, a Bluetooth host
 * connecting), calls zmk_endpoints_clear_current(): it clears the keyboard, consumer and mouse
 * reports and sends the keyboard and consumer ones to the old output, but never the mouse report.
 * A button held at that moment (&mkp MB4 = Back) stays down on the old host: the later release
 * goes to the new output. Windows lists this keyboard as a mouse on USB and on Bluetooth at once,
 * so the stuck X1 is live there until another report comes on that link.
 *
 * Here, on ZMK's endpoint-changed event (raised right after the clear, in the same call, before
 * any new key event), the cleared mouse report is sent to the transport that is not selected
 * now. For a USB <-> Bluetooth change that is the one the output left. Only when the report is
 * all zero (nothing pressed since the clear), and over USB only while USB is configured and not
 * suspended: a suspended bus would turn the send into a remote wakeup of the PC. A zero report to
 * a host that held nothing changes nothing.
 *
 * A change from one Bluetooth profile to another raises the same event with the transport still
 * Bluetooth, so the zero report goes to USB, which was not the output: harmless, and nothing at
 * all while USB is suspended or gone. The old Bluetooth host is not released here: ZMK's HOG code
 * only sends to the active profile, which has changed by then. &bt_sel (bt_select.c, #2097) does
 * that, before the profile is selected.
 *
 * Start/stop: one send per output change, in whatever context ZMK raises it. No timer, no
 * boot work.
 */

#include <zephyr/kernel.h>
#include <zephyr/logging/log.h>

#include <zmk/endpoints.h>
#include <zmk/event_manager.h>
#include <zmk/events/endpoint_changed.h>
#include <zmk/hid.h>
#if IS_ENABLED(CONFIG_ZMK_USB)
#include <zephyr/usb/usb_device.h>
#include <zmk/usb.h>
#include <zmk/usb_hid.h>
#endif
#if IS_ENABLED(CONFIG_ZMK_BLE)
#include <zmk/ble.h>
#include <zmk/hog.h>
#endif

LOG_MODULE_DECLARE(zmk, CONFIG_ZMK_LOG_LEVEL);

static bool mouse_report_is_zero(const struct zmk_hid_mouse_report_body *b) {
    return b->buttons == 0 && b->d_x == 0 && b->d_y == 0 && b->d_scroll_x == 0 &&
           b->d_scroll_y == 0;
}

/* Sends the (cleared) mouse report to the transport that `now` is not. 0, or the send's error;
 * -EAGAIN when the report isn't zero; -ENODEV when that transport can't be sent to. */
static int endpoint_release_other(enum zmk_transport now) {
    struct zmk_hid_mouse_report *report = zmk_hid_get_mouse_report();
    if (!mouse_report_is_zero(&report->body)) {
        return -EAGAIN;
    }
    switch (now) {
    case ZMK_TRANSPORT_BLE:
#if IS_ENABLED(CONFIG_ZMK_USB)
        if (zmk_usb_is_hid_ready() && zmk_usb_get_status() != USB_DC_SUSPEND) {
            return zmk_usb_hid_send_mouse_report();
        }
#endif
        return -ENODEV;
    case ZMK_TRANSPORT_USB:
#if IS_ENABLED(CONFIG_ZMK_BLE)
        if (zmk_ble_active_profile_is_connected()) {
            /* The checked copy: the input thread may write the global report meanwhile. */
            struct zmk_hid_mouse_report_body zero = report->body;
            if (!mouse_report_is_zero(&zero)) {
                return -EAGAIN;
            }
            return zmk_hog_send_mouse_report(&zero);
        }
#endif
        return -ENODEV;
    }
    return -ENODEV;
}

static int endpoint_release_listener(const zmk_event_t *eh) {
    const struct zmk_endpoint_changed *ev = as_zmk_endpoint_changed(eh);
    if (ev == NULL) {
        return ZMK_EV_EVENT_BUBBLE;
    }
    int err = endpoint_release_other(ev->endpoint.transport);
    if (err && err != -ENODEV) {
        LOG_WRN("endpoint_release: mouse release to the old output not sent: %d", err);
    }
    return ZMK_EV_EVENT_BUBBLE;
}

ZMK_LISTENER(endpoint_release, endpoint_release_listener);
ZMK_SUBSCRIPTION(endpoint_release, zmk_endpoint_changed);
