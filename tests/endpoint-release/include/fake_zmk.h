/* endpoint-release test: the few ZMK v0.3.0 / Zephyr 3.5 names widgets/endpoint_release.c uses,
 * with the same shapes (zmk/endpoints_types.h, zmk/hid.h, zmk/usb.h, zmk/hog.h). Every ZMK and
 * Zephyr header the source includes is a one-line stub that includes this file.
 * SPDX-License-Identifier: MIT */
#pragma once
#include <errno.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

/* IS_ENABLED, as Zephyr does it */
#define Z_ER_XXXX1 Z_ER_YYYY,
#define IS_ENABLED(config_macro) Z_ER_IS_ENABLED1(config_macro)
#define Z_ER_IS_ENABLED1(config_macro) Z_ER_IS_ENABLED2(Z_ER_XXXX##config_macro)
#define Z_ER_IS_ENABLED2(one_or_two_args) Z_ER_IS_ENABLED3(one_or_two_args 1, 0)
#define Z_ER_IS_ENABLED3(ignore_this, val, ...) val

#define CONFIG_ZMK_USB 1
#define CONFIG_ZMK_BLE 1
#define CONFIG_ZMK_POINTING 1

#define LOG_MODULE_DECLARE(...) extern int fake_log_module
void fake_log(const char *fmt, ...);
#define LOG_WRN(...) fake_log(__VA_ARGS__)

/* zmk/endpoints_types.h */
enum zmk_transport {
    ZMK_TRANSPORT_USB,
    ZMK_TRANSPORT_BLE,
};
struct zmk_endpoint_instance {
    enum zmk_transport transport;
    struct {
        int profile_index;
    } ble;
};

/* zmk/event_manager.h, zmk/events/endpoint_changed.h */
typedef struct {
    int type;
} zmk_event_t;
#define FAKE_EV_ENDPOINT_CHANGED 1
struct zmk_endpoint_changed {
    struct zmk_endpoint_instance endpoint;
};
const struct zmk_endpoint_changed *as_zmk_endpoint_changed(const zmk_event_t *eh);
#define ZMK_EV_EVENT_BUBBLE 0
typedef int (*fake_listener_cb)(const zmk_event_t *eh);
#define ZMK_LISTENER(name, cb) const fake_listener_cb fake_listener_##name = cb
#define ZMK_SUBSCRIPTION(name, ev) extern const fake_listener_cb fake_listener_##name

/* zmk/hid.h */
typedef uint8_t zmk_mouse_button_flags_t;
struct zmk_hid_mouse_report_body {
    zmk_mouse_button_flags_t buttons;
    int16_t d_x;
    int16_t d_y;
    int16_t d_scroll_y;
    int16_t d_scroll_x;
};
struct zmk_hid_mouse_report {
    uint8_t report_id;
    struct zmk_hid_mouse_report_body body;
};
struct zmk_hid_mouse_report *zmk_hid_get_mouse_report(void);

void zmk_hid_keyboard_clear(void);
void zmk_hid_consumer_clear(void);
void zmk_hid_mouse_clear(void);
#define HID_USAGE_KEY 0x07
#define HID_USAGE_CONSUMER 0x0C

/* zmk/endpoints.h */
struct zmk_endpoint_instance zmk_endpoints_selected(void);
int zmk_endpoints_send_report(uint16_t usage_page);
int zmk_endpoints_send_mouse_report(void);

/* zephyr/kernel.h: work items */
struct k_work;
typedef void (*k_work_handler_t)(struct k_work *work);
struct k_work {
    k_work_handler_t handler;
};
struct k_work_q {
    int unused;
};
#define K_WORK_DEFINE(name, work_handler) struct k_work name = {work_handler}
int k_work_submit(struct k_work *work);
int k_work_submit_to_queue(struct k_work_q *queue, struct k_work *work);

/* zmk/ble.h (profile) */
#define ZMK_BLE_PROFILE_COUNT 5
uint8_t zmk_ble_active_profile_index(void);
int zmk_ble_prof_select(uint8_t index);

/* zephyr/usb/usb_device.h, zmk/usb.h, zmk/usb_hid.h */
enum usb_dc_status_code {
    USB_DC_ERROR,
    USB_DC_RESET,
    USB_DC_CONNECTED,
    USB_DC_CONFIGURED,
    USB_DC_DISCONNECTED,
    USB_DC_SUSPEND,
    USB_DC_RESUME,
    USB_DC_INTERFACE,
    USB_DC_SET_HALT,
    USB_DC_CLEAR_HALT,
    USB_DC_SOF,
    USB_DC_UNKNOWN,
};
enum usb_dc_status_code zmk_usb_get_status(void);
bool zmk_usb_is_hid_ready(void);
int zmk_usb_hid_send_mouse_report(void);

/* zmk/ble.h, zmk/hog.h */
bool zmk_ble_active_profile_is_connected(void);
int zmk_hog_send_mouse_report(struct zmk_hid_mouse_report_body *body);
