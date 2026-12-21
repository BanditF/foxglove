/*
 * The core of &bt_sel (#2097): let go of everything on the Bluetooth host being left, then select
 * the new profile. Its own header so tests/endpoint-release builds it on a host.
 * SPDX-License-Identifier: MIT
 *
 * Why ZMK v0.3.0's &bt BT_SEL n leaves the old host holding things: zmk_ble_prof_select() sets
 * the active profile, then update_current_endpoint() clears the reports and sends them. The
 * zmk_hog_send_*_report() calls only QUEUE the report on hog_work_q; the host is chosen when that
 * work runs, from the then-active profile. So the clear lands on the NEW host.
 *
 * Here the keyboard, consumer and mouse reports are cleared and queued while the old profile is
 * still the active one. The select itself waits for a barrier: a work item queued on hog_work_q
 * after those reports, so it runs after they went out to the old host. The barrier does not
 * select (that would run zmk_ble_prof_select on the HOG thread); it submits a work item on the
 * system work queue that does. The new host then gets ZMK's own clear: all zero, so it starts
 * clean. Not done: when the output is USB (the old profile isn't the output), when the profile
 * doesn't change, or for an out-of-range profile (-ERANGE before anything is cleared). With a
 * disconnected old host, HOG's send callback finds no connection and returns, taking one queued
 * message with it; the rest stay queued and go to whichever host is active at the next drain
 * (all-zero releases, harmless). The select still happens.
 *
 * A second press before the barrier has run only updates the profile to select: the profile is
 * not compared with the still-old active one, so press 1 then 0 ends on 0.
 *
 * This ties to ZMK v0.3.0 internals (pinned in config/west.yml): the non-static hog_work_q of
 * app/src/hog.c and its queued sends. Re-check both when the pin moves.
 */
#pragma once

#include <errno.h>

#include <zephyr/kernel.h>

#include <zmk/ble.h>
#include <zmk/endpoints.h>
#include <zmk/hid.h> /* HID_USAGE_KEY, HID_USAGE_CONSUMER (hid_usage_pages.h) */

extern struct k_work_q hog_work_q;

static uint8_t bt_sel_pending;  /* the profile the barrier will select; the last press wins */
static bool bt_sel_is_pending; /* a barrier is queued or its select not yet run */

static void bt_sel_select_work(struct k_work *work) {
    bt_sel_is_pending = false;
    (void)zmk_ble_prof_select(bt_sel_pending);
}
static K_WORK_DEFINE(bt_sel_work, bt_sel_select_work);

/* On the HOG thread, after the queued releases: hand the select to the system work queue. */
static void bt_sel_barrier_work(struct k_work *work) { (void)k_work_submit(&bt_sel_work); }
static K_WORK_DEFINE(bt_sel_barrier, bt_sel_barrier_work);

static inline int bt_select_release_first(uint32_t profile) {
    if (profile >= ZMK_BLE_PROFILE_COUNT) {
        return -ERANGE;
    }
    if (bt_sel_is_pending) {
        bt_sel_pending = (uint8_t)profile;
        return 0;
    }
    if (zmk_endpoints_selected().transport == ZMK_TRANSPORT_BLE &&
        profile != zmk_ble_active_profile_index()) {
        zmk_hid_keyboard_clear();
        zmk_hid_consumer_clear();
        (void)zmk_endpoints_send_report(HID_USAGE_KEY);
        (void)zmk_endpoints_send_report(HID_USAGE_CONSUMER);
#if IS_ENABLED(CONFIG_ZMK_POINTING)
        zmk_hid_mouse_clear();
        (void)zmk_endpoints_send_mouse_report();
#endif
        bt_sel_pending = (uint8_t)profile;
        if (k_work_submit_to_queue(&hog_work_q, &bt_sel_barrier) >= 0) {
            bt_sel_is_pending = true;
            return 0;
        }
        /* The barrier could not be queued: select now (the old host may keep what it held). */
    }
    return zmk_ble_prof_select((uint8_t)profile);
}
