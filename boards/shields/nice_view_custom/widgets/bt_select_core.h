/*
 * The core of &bt_sel (#2097): let go of everything on the Bluetooth host being left, then select
 * the new profile. Its own header so tests/endpoint-release builds it on a host.
 * SPDX-License-Identifier: MIT
 *
 * ZMK v0.3.0's &bt BT_SEL n calls zmk_ble_prof_select(), which changes the active profile first;
 * the clear that follows (update_current_endpoint -> zmk_endpoints_clear_current) is sent through
 * HOG, and HOG sends only to the active profile: so the keyboard and consumer releases, and the
 * mouse one, all reach the NEW host. Whatever was held stays down on the old one.
 *
 * Here the keyboard, consumer and mouse reports are cleared and sent while the old profile is
 * still the active one, then the profile is selected. The new host gets ZMK's own clear after
 * that: an all-zero set of reports, so it starts clean. Only when the output is Bluetooth (on USB
 * the old profile isn't the output; its host isn't being typed to) and the profile really
 * changes. A send to a disconnected host fails quietly; the select still happens.
 */
#pragma once

#include <errno.h>

#include <dt-bindings/zmk/hid_usage_pages.h>
#include <zmk/ble.h>
#include <zmk/endpoints.h>
#include <zmk/hid.h>

static inline int bt_select_release_first(uint8_t profile) {
    if (IS_ENABLED(CONFIG_ZMK_BLE) && zmk_endpoints_selected().transport == ZMK_TRANSPORT_BLE &&
        profile != zmk_ble_active_profile_index()) {
        zmk_hid_keyboard_clear();
        zmk_hid_consumer_clear();
        (void)zmk_endpoints_send_report(HID_USAGE_KEY);
        (void)zmk_endpoints_send_report(HID_USAGE_CONSUMER);
#if IS_ENABLED(CONFIG_ZMK_POINTING)
        zmk_hid_mouse_clear();
        (void)zmk_endpoints_send_mouse_report();
#endif
    }
    return zmk_ble_prof_select(profile);
}
