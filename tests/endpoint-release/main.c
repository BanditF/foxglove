/* endpoint-release (#2093): widgets/endpoint_release.c on a host, against a model of ZMK v0.3.0's
 * output change (app/src/endpoints.c: update_current_endpoint -> zmk_endpoints_clear_current,
 * which sends the old output the cleared keyboard and consumer reports but not the mouse one,
 * then raise_zmk_endpoint_changed). Two fake hosts keep the last mouse report each received.
 *   build.ps1 (MSVC) or run.sh (gcc); exit 0 when every case passes.
 * SPDX-License-Identifier: MIT */
#include <stdarg.h>
#include <stdbool.h>
#include <stdio.h>
#include <string.h>

#include "fake_zmk.h"

/* The sources under test, as they are built into the firmware. */
#include "endpoint_release.c"
#include "bt_select_core.h"

/* ---- the keyboard's state (ZMK's hid.c / endpoints.c, reduced) ---- */
static struct zmk_hid_mouse_report report = {.report_id = 3};
static enum zmk_transport current = ZMK_TRANSPORT_USB;
static bool usb_ready = true;
static enum usb_dc_status_code usb_status = USB_DC_CONFIGURED;
static bool ble_connected = true;
static bool listener_on = true;
static uint8_t active_profile; /* the active Bluetooth profile, 0..4 */
static uint8_t kb_held;        /* the keyboard report: one bit per held key */
static uint8_t cons_held;      /* the consumer report: one bit per held key */

/* ---- the two hosts: the last mouse report each got, and how many ---- */
static struct zmk_hid_mouse_report_body usb_host, ble_hosts[5];
#define ble_host ble_hosts[0]
static uint8_t usb_kb, usb_cons, ble_kb[5], ble_cons[5];
/* Every send, in order: 'U' or the profile digit, then k, c or m. */
static char send_log[128];
static void logsend(char host, char kind) {
    size_t n = strlen(send_log);
    if (n + 2 < sizeof(send_log)) {
        send_log[n] = host;
        send_log[n + 1] = kind;
        send_log[n + 2] = 0;
    }
}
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
    logsend('U', 'm');
    usb_sends++;
    return 0;
}

/* HOG (hog.c): a send only QUEUES the report (by value) on hog_work_q; the host is chosen when
 * the work runs, from the active profile at that time, and a disconnected host drops it. The call
 * returns 0 either way. */
struct hog_item {
    char kind; /* 'k', 'c', 'm' or 'w' (a work item) */
    uint8_t v;
    struct zmk_hid_mouse_report_body m;
    struct k_work *w;
};
static struct hog_item hogq[64];
static int hog_n;
static struct k_work *sysq[8];
static int sys_n;
struct k_work_q hog_work_q;

int k_work_submit_to_queue(struct k_work_q *q, struct k_work *w) {
    (void)q;
    for (int i = 0; i < hog_n; i++) {
        if (hogq[i].kind == 'w' && hogq[i].w == w) {
            return 0; /* already queued */
        }
    }
    hogq[hog_n].kind = 'w';
    hogq[hog_n++].w = w;
    return 1;
}
int k_work_submit(struct k_work *w) {
    for (int i = 0; i < sys_n; i++) {
        if (sysq[i] == w) {
            return 0;
        }
    }
    sysq[sys_n++] = w;
    return 1;
}
static void hog_queue(char kind, uint8_t v) {
    hogq[hog_n].kind = kind;
    hogq[hog_n++].v = v;
}
int zmk_hog_send_mouse_report(struct zmk_hid_mouse_report_body *body) {
    hogq[hog_n].kind = 'm';
    hogq[hog_n++].m = *body;
    return 0;
}

/* The HOG thread, then the system work queue, until both are empty. Called only after the
 * behavior (or the key event) that queued the work has returned: both run to completion. */
static void run_queues(void) {
    for (int guard = 0; guard < 16 && (hog_n || sys_n); guard++) {
        int n = hog_n;
        struct hog_item items[64];
        memcpy(items, hogq, sizeof(items));
        hog_n = 0;
        for (int i = 0; i < n; i++) {
            struct hog_item *it = &items[i];
            if (it->kind == 'w') {
                it->w->handler(it->w);
            } else if (ble_connected) {
                char h = (char)('0' + active_profile);
                if (it->kind == 'k') {
                    ble_kb[active_profile] = it->v;
                } else if (it->kind == 'c') {
                    ble_cons[active_profile] = it->v;
                } else {
                    ble_hosts[active_profile] = it->m;
                    ble_sends++;
                }
                logsend(h, it->kind);
            }
        }
        struct k_work *todo[8];
        int m = sys_n;
        memcpy(todo, sysq, sizeof(todo));
        sys_n = 0;
        for (int i = 0; i < m; i++) {
            todo[i]->handler(todo[i]);
        }
    }
}

void zmk_hid_keyboard_clear(void) { kb_held = 0; }
void zmk_hid_consumer_clear(void) { cons_held = 0; }
void zmk_hid_mouse_clear(void) { memset(&report.body, 0, sizeof(report.body)); }
struct zmk_endpoint_instance zmk_endpoints_selected(void) {
    struct zmk_endpoint_instance e = {.transport = current};
    e.ble.profile_index = active_profile;
    return e;
}
uint8_t zmk_ble_active_profile_index(void) { return active_profile; }

/* zmk_endpoints_send_report: to the selected output (over Bluetooth, HOG: the ACTIVE profile). */
int zmk_endpoints_send_report(uint16_t usage_page) {
    char kind = usage_page == HID_USAGE_KEY ? 'k' : 'c';
    uint8_t v = usage_page == HID_USAGE_KEY ? kb_held : cons_held;
    if (current == ZMK_TRANSPORT_USB) {
        (usage_page == HID_USAGE_KEY ? &usb_kb : &usb_cons)[0] = v;
        logsend('U', kind);
        return 0;
    }
    hog_queue(kind, v); /* queued: resolved at run_queues() */
    return 0;
}
static void send_mouse(void);
int zmk_endpoints_send_mouse_report(void) {
    send_mouse();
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
    run_queues();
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
    run_queues();
}

/* The clear and the event of a Bluetooth profile change while the output is Bluetooth, the
 * transport still Bluetooth. */
static void profile_change(int to) {
    memset(&report.body, 0, sizeof(report.body));
    changed_event.endpoint.transport = ZMK_TRANSPORT_BLE;
    changed_event.endpoint.ble.profile_index = to;
    if (listener_on) {
        fake_listener_endpoint_release(&raised);
    }
}

/* &bt BT_SEL n of ZMK v0.3.0: zmk_ble_prof_select() changes the active profile, then
 * update_current_endpoint() clears and queues the keyboard and consumer reports (the HOG thread
 * resolves their host later, from the by-then NEW profile), then the endpoint-changed event. The
 * mouse report is cleared and not sent. */
int zmk_ble_prof_select(uint8_t to) {
    if (to == active_profile) {
        return 0;
    }
    active_profile = to;
    if (current == ZMK_TRANSPORT_USB) {
        return 0; /* the selected output is the same: no clear, no event */
    }
    kb_held = 0;
    cons_held = 0;
    zmk_endpoints_send_report(HID_USAGE_KEY);
    zmk_endpoints_send_report(HID_USAGE_CONSUMER);
    profile_change(to);
    return 0;
}

static void reset(void) {
    memset(&report.body, 0, sizeof(report.body));
    memset(&usb_host, 0, sizeof(usb_host));
    memset(ble_hosts, 0, sizeof(ble_hosts));
    memset(ble_kb, 0, sizeof(ble_kb));
    memset(ble_cons, 0, sizeof(ble_cons));
    hog_n = sys_n = 0;
    bt_sel_is_pending = false;
    usb_kb = usb_cons = kb_held = cons_held = 0;
    active_profile = 0;
    send_log[0] = 0;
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
    zmk_ble_prof_select(1);
    run_queues();
    CHECK(usb_sends == 1 && usb_host.buttons == 0 && usb_host.d_x == 0 && usb_host.d_y == 0);
    CHECK(ble_sends == ble_before && usb_wakeups == 0 && warnings == 0);
    /* The old Bluetooth host is not released (#2097): it still holds Back. */
    CHECK(ble_host.buttons == 0x08);
    reset();
    current = ZMK_TRANSPORT_BLE;
    usb_status = USB_DC_SUSPEND;
    zmk_ble_prof_select(2);
    run_queues();
    CHECK(usb_sends == 0 && usb_wakeups == 0 && ble_sends == 0 && warnings == 0);

    printf("case: stock BT_SEL leaves a held key, consumer key and Back on the old host: #2097\n");
    reset();
    current = ZMK_TRANSPORT_BLE;
    kb_held = 1;
    cons_held = 1;
    zmk_endpoints_send_report(HID_USAGE_KEY);
    zmk_endpoints_send_report(HID_USAGE_CONSUMER);
    mb4(true);
    zmk_ble_prof_select(1);
    run_queues();
    CHECK(ble_kb[0] == 1 && ble_cons[0] == 1 && ble_hosts[0].buttons == 0x08); /* stuck */
    CHECK(ble_kb[1] == 0 && ble_cons[1] == 0 && ble_hosts[1].buttons == 0);

    printf("case: &bt_sel: the old host sees everything released, the new one starts clean\n");
    reset();
    current = ZMK_TRANSPORT_BLE;
    kb_held = 1;
    cons_held = 1;
    zmk_endpoints_send_report(HID_USAGE_KEY);
    zmk_endpoints_send_report(HID_USAGE_CONSUMER);
    mb4(true);
    CHECK(ble_kb[0] == 1 && ble_hosts[0].buttons == 0x08);
    CHECK(bt_select_release_first(1) == 0);
    /* The behavior has returned: the profile is still the old one, the releases only queued. */
    CHECK(active_profile == 0 && hog_n == 4 && sys_n == 0);
    run_queues(); /* the HOG thread: releases, then the barrier; the system queue: the select */
    CHECK(active_profile == 1);
    CHECK(ble_kb[0] == 0 && ble_cons[0] == 0 && ble_hosts[0].buttons == 0);
    CHECK(ble_kb[1] == 0 && ble_cons[1] == 0 && ble_hosts[1].buttons == 0);
    /* the order: the old host (0) gets all three before the new one (1) gets any */
    CHECK(strncmp(send_log, "0k0c0m0k0c0mUm1k1c", 18) == 0);
    mb4(false); /* the physical release goes to the new host: nothing stuck anywhere */
    CHECK(ble_hosts[0].buttons == 0 && ble_hosts[1].buttons == 0);
    CHECK(usb_wakeups == 0 && warnings == 0);

    printf("case: &bt_sel to the same profile: nothing cleared or sent\n");
    reset();
    current = ZMK_TRANSPORT_BLE;
    kb_held = 1;
    mb4(true);
    int before = ble_sends;
    CHECK(bt_select_release_first(0) == 0);
    CHECK(kb_held == 1 && ble_hosts[0].buttons == 0x08 && ble_sends == before);

    printf("case: &bt_sel with the output on USB: the held state is left alone\n");
    reset();
    kb_held = 1;
    mb4(true);
    CHECK(bt_select_release_first(2) == 0);
    CHECK(active_profile == 2 && usb_host.buttons == 0x08 && kb_held == 1);
    CHECK(strchr(send_log, '0') == NULL && strchr(send_log, '2') == NULL);

    printf("case: &bt_sel with the old host disconnected: still selects, no warning\n");
    reset();
    current = ZMK_TRANSPORT_BLE;
    ble_connected = false;
    kb_held = 1;
    CHECK(bt_select_release_first(3) == 0);
    run_queues();
    CHECK(active_profile == 3 && ble_sends == 0 && warnings == 0 && ble_kb[0] == 0);

    printf("case: &bt_sel 1 then &bt_sel 0 before the barrier runs: ends on 0, old host released\n");
    reset();
    current = ZMK_TRANSPORT_BLE;
    kb_held = 1;
    zmk_endpoints_send_report(HID_USAGE_KEY);
    mb4(true);
    CHECK(bt_select_release_first(1) == 0);
    CHECK(bt_select_release_first(0) == 0);
    CHECK(active_profile == 0);
    run_queues();
    CHECK(active_profile == 0 && ble_kb[0] == 0 && ble_hosts[0].buttons == 0);
    CHECK(ble_kb[1] == 0 && ble_hosts[1].buttons == 0);
    /* and a later press works again */
    CHECK(bt_select_release_first(2) == 0);
    run_queues();
    CHECK(active_profile == 2);

    printf("case: &bt_sel 1 then &bt_sel 2 before the barrier runs: ends on 2\n");
    reset();
    current = ZMK_TRANSPORT_BLE;
    CHECK(bt_select_release_first(1) == 0 && bt_select_release_first(2) == 0);
    run_queues();
    CHECK(active_profile == 2);

    printf("case: &bt_sel out of range: -ERANGE before anything is cleared\n");
    reset();
    current = ZMK_TRANSPORT_BLE;
    kb_held = 1;
    CHECK(bt_select_release_first(5) == -ERANGE && bt_select_release_first(255) == -ERANGE);
    CHECK(bt_select_release_first(256) == -ERANGE && bt_select_release_first(4096) == -ERANGE);
    CHECK(kb_held == 1 && hog_n == 0 && sys_n == 0 && active_profile == 0);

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
