/* endpoint-release (#2093): widgets/endpoint_release.c on a host, against a model of ZMK v0.3.0's
 * output change (app/src/endpoints.c: update_current_endpoint -> zmk_endpoints_clear_current,
 * which sends the old output the cleared keyboard and consumer reports but not the mouse one,
 * then raise_zmk_endpoint_changed). Two fake hosts keep the last mouse report each received.
 *   build.ps1 (MSVC) or run.sh (gcc); exit 0 when every case passes.
 * SPDX-License-Identifier: MIT */
#include <stdarg.h>
#include <stdio.h>
#include <string.h>

#include "fake_zmk.h"

/* The source under test, as it is built into the firmware. */
#include "endpoint_release.c"

/* ---- the keyboard's state (ZMK's hid.c / endpoints.c, reduced) ---- */
static struct zmk_hid_mouse_report report = {.report_id = 3};
static enum zmk_transport current = ZMK_TRANSPORT_USB;
static bool usb_ready = true;
static enum usb_dc_status_code usb_status = USB_DC_CONFIGURED;
static bool ble_connected = true;
static bool listener_on = true;

/* ---- the two hosts: the last mouse report each got, and how many ---- */
static struct zmk_hid_mouse_report_body usb_host, ble_host;
static int usb_sends, ble_sends, usb_wakeups, warnings;

void fake_log(const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    printf("  log: ");
    vprintf(fmt, ap);
    printf("\n");
    va_end(ap);
    warnings++;
}

struct zmk_hid_mouse_report *zmk_hid_get_mouse_report(void) { return &report; }
enum usb_dc_status_code zmk_usb_get_status(void) { return usb_status; }
bool zmk_usb_is_hid_ready(void) { return usb_ready; }
bool zmk_ble_active_profile_is_connected(void) { return ble_connected; }

/* usb_hid.c: a suspended bus turns a send into a remote wakeup of the PC. */
int zmk_usb_hid_send_mouse_report(void) {
    if (usb_status == USB_DC_SUSPEND) {
        usb_wakeups++;
        return 0;
    }
    if (!usb_ready) {
        return -ENODEV;
    }
    usb_host = report.body;
    usb_sends++;
    return 0;
}

int zmk_hog_send_mouse_report(struct zmk_hid_mouse_report_body *body) {
    if (!ble_connected) {
        return -ENOTCONN;
    }
    ble_host = *body;
    ble_sends++;
    return 0;
}

static struct zmk_endpoint_changed changed_event;
static zmk_event_t raised = {FAKE_EV_ENDPOINT_CHANGED};

const struct zmk_endpoint_changed *as_zmk_endpoint_changed(const zmk_event_t *eh) {
    return eh->type == FAKE_EV_ENDPOINT_CHANGED ? &changed_event : NULL;
}

/* zmk_endpoints_send_mouse_report: to the selected output. */
static void send_mouse(void) {
    if (current == ZMK_TRANSPORT_USB) {
        zmk_usb_hid_send_mouse_report();
    } else {
        zmk_hog_send_mouse_report(&report.body);
    }
}

/* &mkp MB4 press and release (behavior_mouse_key_press.c -> zmk_hid_mouse_buttons_press). */
static void mb4(bool down) {
    if (down) {
        report.body.buttons |= 0x08;
    } else {
        report.body.buttons &= (zmk_mouse_button_flags_t)~0x08;
    }
    send_mouse();
}

/* update_current_endpoint() of ZMK v0.3.0 when the selected output becomes `to`. */
static void output_change(enum zmk_transport to) {
    if (to == current) {
        return;
    }
    /* zmk_endpoints_clear_current(): keyboard and consumer cleared and sent (not modelled), the
     * mouse report cleared and NOT sent. */
    memset(&report.body, 0, sizeof(report.body));
    current = to;
    changed_event.endpoint.transport = to;
    if (listener_on) {
        fake_listener_endpoint_release(&raised);
    }
}

/* A Bluetooth profile change while the output is Bluetooth (zmk_ble_prof_select, then
 * update_current_endpoint): the same clear and event, the transport still Bluetooth. */
static void profile_change(int to) {
    memset(&report.body, 0, sizeof(report.body));
    changed_event.endpoint.transport = ZMK_TRANSPORT_BLE;
    changed_event.endpoint.ble.profile_index = to;
    if (listener_on) {
        fake_listener_endpoint_release(&raised);
    }
}

static void reset(void) {
    memset(&report.body, 0, sizeof(report.body));
    memset(&usb_host, 0, sizeof(usb_host));
    memset(&ble_host, 0, sizeof(ble_host));
    current = ZMK_TRANSPORT_USB;
    usb_ready = true;
    usb_status = USB_DC_CONFIGURED;
    ble_connected = true;
    listener_on = true;
    usb_sends = ble_sends = usb_wakeups = warnings = 0;
}

static int failures;
#define CHECK(cond)                                                                                \
    do {                                                                                           \
        if (!(cond)) {                                                                             \
            printf("  FAIL line %d: %s\n", __LINE__, #cond);                                       \
            failures++;                                                                            \
        }                                                                                          \
    } while (0)

int main(void) {
    printf("case: ZMK alone (listener off) leaves Back held on USB: the defect\n");
    reset();
    listener_on = false;
    mb4(true);
    output_change(ZMK_TRANSPORT_BLE);
    mb4(false);
    CHECK(usb_host.buttons == 0x08);
    CHECK(ble_host.buttons == 0);

    printf("case: USB -> Bluetooth with Back held: USB gets the release\n");
    reset();
    mb4(true);
    CHECK(usb_host.buttons == 0x08);
    output_change(ZMK_TRANSPORT_BLE);
    CHECK(usb_host.buttons == 0);
    mb4(false);
    CHECK(usb_host.buttons == 0 && ble_host.buttons == 0);
    CHECK(usb_sends == 2 && warnings == 0);

    printf("case: Bluetooth -> USB with Back held: Bluetooth gets the release\n");
    reset();
    current = ZMK_TRANSPORT_BLE;
    mb4(true);
    CHECK(ble_host.buttons == 0x08);
    output_change(ZMK_TRANSPORT_USB);
    CHECK(ble_host.buttons == 0);
    mb4(false);
    CHECK(usb_host.buttons == 0 && ble_host.buttons == 0);
    CHECK(ble_sends == 2 && warnings == 0);

    printf("case: nothing held: a zero report to the old output, nothing else\n");
    reset();
    output_change(ZMK_TRANSPORT_BLE);
    CHECK(usb_sends == 1 && ble_sends == 0 && usb_host.buttons == 0);

    printf("case: USB suspended (PC asleep): no send, so no remote wakeup\n");
    reset();
    usb_status = USB_DC_SUSPEND;
    output_change(ZMK_TRANSPORT_BLE);
    CHECK(usb_wakeups == 0 && usb_sends == 0 && warnings == 0);

    printf("case: USB gone (cable out): nothing sent, no warning\n");
    reset();
    mb4(true);
    usb_ready = false;
    usb_status = USB_DC_DISCONNECTED;
    output_change(ZMK_TRANSPORT_BLE);
    CHECK(usb_sends == 1 && warnings == 0);

    printf("case: Bluetooth host gone: nothing sent, no warning\n");
    reset();
    current = ZMK_TRANSPORT_BLE;
    ble_connected = false;
    output_change(ZMK_TRANSPORT_USB);
    CHECK(ble_sends == 0 && warnings == 0);

    printf("case: Bluetooth profile to profile: a zero report to USB only, never a wakeup\n");
    reset();
    current = ZMK_TRANSPORT_BLE;
    mb4(true);
    int ble_before = ble_sends;
    profile_change(1);
    CHECK(usb_sends == 1 && usb_host.buttons == 0 && usb_host.d_x == 0 && usb_host.d_y == 0);
    CHECK(ble_sends == ble_before && usb_wakeups == 0 && warnings == 0);
    /* The old Bluetooth host is not released (#2097): it still holds Back. */
    CHECK(ble_host.buttons == 0x08);
    reset();
    current = ZMK_TRANSPORT_BLE;
    usb_status = USB_DC_SUSPEND;
    profile_change(2);
    CHECK(usb_sends == 0 && usb_wakeups == 0 && ble_sends == 0 && warnings == 0);

    printf("case: a report that isn't zero is never sent to the old output\n");
    reset();
    report.body.buttons = 0x01;
    CHECK(endpoint_release_other(ZMK_TRANSPORT_BLE) == -EAGAIN);
    CHECK(usb_sends == 0);

    printf("case: another event: bubbles, sends nothing\n");
    reset();
    zmk_event_t other = {99};
    CHECK(fake_listener_endpoint_release(&other) == ZMK_EV_EVENT_BUBBLE);
    CHECK(usb_sends == 0 && ble_sends == 0);

    if (failures) {
        printf("endpoint-release: %d check(s) failed\n", failures);
        return 1;
    }
    printf("endpoint-release: all cases passed\n");
    return 0;
}
