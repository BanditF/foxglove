/*
 * &bt_sel n (#2097; bt_select_core.h): &bt BT_SEL n, but the host being left is let go first.
 * ZMK v0.3.0 would send the releases to the new host and leave keys and mouse buttons held at
 * the moment of the switch down on the old one.
 *
 * Start/stop: runs on the press only; no timer, no boot work.
 * SPDX-License-Identifier: MIT
 */

#include <zephyr/device.h>
#include <zephyr/kernel.h>

#include <drivers/behavior.h>
#include <zmk/behavior.h>

#include "bt_select_core.h"

static int bt_sel_pressed(struct zmk_behavior_binding *binding,
                          struct zmk_behavior_binding_event event) {
    return bt_select_release_first((uint8_t)binding->param1);
}

static int bt_sel_released(struct zmk_behavior_binding *binding,
                           struct zmk_behavior_binding_event event) {
    return ZMK_BEHAVIOR_OPAQUE;
}

static const struct behavior_driver_api bt_sel_api = {
    .locality = BEHAVIOR_LOCALITY_CENTRAL,
    .binding_pressed = bt_sel_pressed,
    .binding_released = bt_sel_released,
};

#define DT_DRV_COMPAT foxglove_behavior_bt_sel
#define BT_SEL_INST(n)                                                                             \
    BEHAVIOR_DT_INST_DEFINE(n, NULL, NULL, NULL, NULL, POST_KERNEL,                                \
                            CONFIG_KERNEL_INIT_PRIORITY_DEFAULT, &bt_sel_api);
DT_INST_FOREACH_STATUS_OKAY(BT_SEL_INST)
#undef DT_DRV_COMPAT
