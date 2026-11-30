use crate::core::aacp::commands::NoiseControlMode;
use crate::core::device::AirPodsDeviceState;
use crate::system::config::{save_config, AppConfig};
use crate::ui::UiEvent;
use ksni::menu::*;
use ksni::{Icon, ToolTip, Tray};
use std::sync::Arc;
use tokio::sync::{mpsc, RwLock};

/// Applies a noise-control mode the way every entry point does: push it to the
/// accessory, then publish the updated device state. The accessory never
/// echoes the mode back, so without this shared publish the window and tray
/// would show the old mode until restart. One helper instead of three copies
/// (tray daemon closure, tray GUI closure, controller).
pub async fn apply_noise_mode(
    aacp: &Arc<crate::core::aacp::AacpManager>,
    device_state: &Arc<RwLock<Option<AirPodsDeviceState>>>,
    ui_tx: &mpsc::UnboundedSender<UiEvent>,
    mode: NoiseControlMode,
) {
    let _ = aacp.set_noise_mode(mode).await;
    let updated = {
        let mut guard = device_state.write().await;
        match guard.as_mut() {
            Some(state) => {
                state.noise_mode = mode;
                Some(state.clone())
            }
            None => None,
        }
    };
    if let Some(state) = updated {
        let _ = ui_tx.send(UiEvent::DeviceStateUpdated(state));
    }
}

/// Applies an ear-detection toggle the way every entry point does: persist it,
/// push it to the accessory, and publish the updated device state.
pub async fn apply_ear_detection_toggle(
    aacp: &Arc<crate::core::aacp::AacpManager>,
    config: &Arc<std::sync::RwLock<AppConfig>>,
    device_state: &Arc<RwLock<Option<AirPodsDeviceState>>>,
    ui_tx: &mpsc::UnboundedSender<UiEvent>,
    enabled: bool,
) {
    if let Ok(mut c) = config.write() {
        c.ear_detection_enabled = enabled;
        save_config(&c);
    }
    let _ = aacp.set_ear_detection(enabled).await;
    let updated = {
        let mut guard = device_state.write().await;
        match guard.as_mut() {
            Some(state) => {
                state.ear_detection_enabled = enabled;
                Some(state.clone())
            }
            None => None,
        }
    };
    if let Some(state) = updated {
        let _ = ui_tx.send(UiEvent::DeviceStateUpdated(state));
    }
}

pub struct RustPodsTray {
    pub device_state: Arc<RwLock<Option<AirPodsDeviceState>>>,
    pub on_open_window: Arc<dyn Fn() + Send + Sync>,
    pub on_set_noise_mode: Arc<dyn Fn(NoiseControlMode) + Send + Sync>,
    pub on_toggle_ear_detection: Arc<dyn Fn(bool) + Send + Sync>,
    /// Requests a graceful application shutdown. `std::process::exit` here
    /// would skip every Drop - most importantly the HRTF client's, which
    /// restores the default audio sink on the way out.
    pub on_quit: Arc<dyn Fn() + Send + Sync>,
}

impl Tray for RustPodsTray {
    fn id(&self) -> String {
        "rustpods".to_string()
    }

    fn title(&self) -> String {
        "RustPods".to_string()
    }

    fn icon_name(&self) -> String {
        // Return an empty string so StatusNotifierItem hosts (Waybar, Niri,
        // Hyprland, Sway, GNOME, KDE) consistently render `icon_pixmap` for both
        // connected (battery ring) and disconnected (RustPods tray mark) states.
        String::new()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        let state_guard = self.device_state.try_read();
        let state_opt = state_guard.ok().and_then(|g| g.clone());

        let (level, charging, connected) = if let Some(state) = state_opt {
            let min_bud = match (state.battery_left, state.battery_right) {
                (Some(l), Some(r)) => Some(l.min(r)),
                (Some(l), None) => Some(l),
                (None, Some(r)) => Some(r),
                (None, None) => None,
            };
            let charging = state.battery_left_charging || state.battery_right_charging;
            (min_bud, charging, state.is_connected)
        } else {
            (None, false, false)
        };

        vec![
            generate_circular_battery_icon(24, level, charging, connected),
            generate_circular_battery_icon(32, level, charging, connected),
            generate_circular_battery_icon(48, level, charging, connected),
            generate_circular_battery_icon(64, level, charging, connected),
        ]
    }

    fn tool_tip(&self) -> ToolTip {
        let state_guard = self.device_state.try_read();
        let state_opt = state_guard.ok().and_then(|g| g.clone());

        if let Some(state) = state_opt {
            if !state.is_connected {
                return ToolTip {
                    icon_name: "io.github.rustpods.RustPods".to_string(),
                    icon_pixmap: vec![],
                    title: format!("{} {}", state.name, rust_i18n::t!("tray.tag_disconnected")),
                    description: rust_i18n::t!("tray.not_connected").to_string(),
                };
            }
            let l = state
                .battery_left
                .map(|v| format!("{}%", v))
                .unwrap_or_else(|| "--".to_string());
            let r = state
                .battery_right
                .map(|v| format!("{}%", v))
                .unwrap_or_else(|| "--".to_string());
            let c = state
                .battery_case
                .map(|v| format!("{}%", v))
                .unwrap_or_else(|| rust_i18n::t!("tray.case_closed").to_string());
            let charge_sym = if state.battery_left_charging || state.battery_right_charging {
                format!(" [{}]", rust_i18n::t!("battery.charging"))
            } else {
                String::new()
            };

            ToolTip {
                icon_name: "io.github.rustpods.RustPods".to_string(),
                icon_pixmap: vec![],
                title: format!("{} (AirPods){}", state.name, charge_sym),
                description: rust_i18n::t!(
                    "tray.tip_description",
                    left = l,
                    right = r,
                    case = c
                )
                .to_string(),
            }
        } else {
            ToolTip {
                icon_name: "io.github.rustpods.RustPods".to_string(),
                icon_pixmap: vec![],
                title: "RustPods".to_string(),
                description: "未连接 AirPods".to_string(),
            }
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        (self.on_open_window)();
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let state_guard = self.device_state.try_read();
        let state_opt = state_guard.ok().and_then(|g| g.clone());

        let mut menu: Vec<MenuItem<Self>> = Vec::new();

        if let Some(state) = state_opt {
            let header_text = if !state.is_connected {
                format!("{} {}", state.name, rust_i18n::t!("tray.tag_disconnected"))
            } else if !state.is_wearing_any()
                && (state.left_in_ear == crate::core::aacp::events::EarStatus::InCase
                    || state.right_in_ear == crate::core::aacp::events::EarStatus::InCase)
            {
                format!("{} {}", state.name, rust_i18n::t!("tray.tag_in_case"))
            } else {
                format!("{} {}", state.name, rust_i18n::t!("tray.tag_connected"))
            };
            menu.push(
                StandardItem {
                    label: header_text,
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            );

            // Battery item (only when connected; disconnected BLE proximity readings
            // are reserved for the case-open popup)
            if state.is_connected {
                let l_str = state
                    .battery_left
                    .map(|v| format!("{}%", v))
                    .unwrap_or_else(|| "--".to_string());
                let r_str = state
                    .battery_right
                    .map(|v| format!("{}%", v))
                    .unwrap_or_else(|| "--".to_string());
                let c_str = state
                    .battery_case
                    .map(|v| format!("{}%", v))
                    .unwrap_or_else(|| rust_i18n::t!("tray.case_closed").to_string());

                let batt_text = rust_i18n::t!(
                    "tray.battery_line",
                    left = l_str,
                    right = r_str,
                    case = c_str
                )
                .to_string();
                menu.push(
                    StandardItem {
                        label: batt_text,
                        enabled: false,
                        ..Default::default()
                    }
                    .into(),
                );
            }

            menu.push(MenuItem::Separator);

            // Noise Control submenu if supported
            if state.capabilities.has_anc {
                let current_mode = state.noise_mode;
                let mut mode_items: Vec<MenuItem<Self>> = Vec::new();

                let on_mode_anc = self.on_set_noise_mode.clone();
                mode_items.push(
                    StandardItem {
                        label: format!(
                            "{} {}",
                            if current_mode == NoiseControlMode::NoiseCancellation {
                                "●"
                            } else {
                                "○"
                            },
                            rust_i18n::t!("noise.anc")
                        ),
                        activate: Box::new(move |_| {
                            on_mode_anc(NoiseControlMode::NoiseCancellation);
                        }),
                        ..Default::default()
                    }
                    .into(),
                );

                let on_mode_trans = self.on_set_noise_mode.clone();
                mode_items.push(
                    StandardItem {
                        label: format!(
                            "{} {}",
                            if current_mode == NoiseControlMode::Transparency {
                                "●"
                            } else {
                                "○"
                            },
                            rust_i18n::t!("noise.transparency")
                        ),
                        activate: Box::new(move |_| {
                            on_mode_trans(NoiseControlMode::Transparency);
                        }),
                        ..Default::default()
                    }
                    .into(),
                );

                if state.capabilities.has_adaptive_audio {
                    let on_mode_adapt = self.on_set_noise_mode.clone();
                    mode_items.push(
                        StandardItem {
                            label: format!(
                                "{} {}",
                                if current_mode == NoiseControlMode::Adaptive {
                                    "●"
                                } else {
                                    "○"
                                },
                                rust_i18n::t!("noise.adaptive")
                            ),
                            activate: Box::new(move |_| {
                                on_mode_adapt(NoiseControlMode::Adaptive);
                            }),
                            ..Default::default()
                        }
                        .into(),
                    );
                }

                let on_mode_off = self.on_set_noise_mode.clone();
                mode_items.push(
                    StandardItem {
                        label: format!(
                            "{} {}",
                            if current_mode == NoiseControlMode::Off {
                                "●"
                            } else {
                                "○"
                            },
                            rust_i18n::t!("noise.off")
                        ),
                        activate: Box::new(move |_| {
                            on_mode_off(NoiseControlMode::Off);
                        }),
                        ..Default::default()
                    }
                    .into(),
                );

                menu.push(
                    SubMenu {
                        label: rust_i18n::t!("tray.noise_control").into(),
                        submenu: mode_items,
                        ..Default::default()
                    }
                    .into(),
                );
            }

            // In-ear detection toggle
            let on_toggle = self.on_toggle_ear_detection.clone();
            let ear_enabled = state.ear_detection_enabled;
            menu.push(
                CheckmarkItem {
                    label: rust_i18n::t!("tray.ear_detection").into(),
                    checked: ear_enabled,
                    activate: Box::new(move |_| {
                        on_toggle(!ear_enabled);
                    }),
                    ..Default::default()
                }
                .into(),
            );
        } else {
            menu.push(
                StandardItem {
                    label: rust_i18n::t!("tray.not_connected").into(),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            );
        }

        menu.push(MenuItem::Separator);

        let on_open = self.on_open_window.clone();
        menu.push(
            StandardItem {
                label: rust_i18n::t!("tray.open_app").into(),
                activate: Box::new(move |_| {
                    on_open();
                }),
                ..Default::default()
            }
            .into(),
        );

        let on_quit = self.on_quit.clone();
        menu.push(
            StandardItem {
                label: rust_i18n::t!("tray.quit").into(),
                activate: Box::new(move |_| {
                    on_quit();
                }),
                ..Default::default()
            }
            .into(),
        );

        menu
    }
}

pub fn generate_circular_battery_icon(
    size: usize,
    level: Option<u8>,
    charging: bool,
    connected: bool,
) -> Icon {
    let mut data = Vec::with_capacity(size * size * 4);
    let sub = 4usize;
    let inv_sub = 1.0 / sub as f32;
    let size_f = size as f32;
    let aa_px = 1.0 / size_f;

    for y in 0..size {
        for x in 0..size {
            let mut acc_r = 0.0f32;
            let mut acc_g = 0.0f32;
            let mut acc_b = 0.0f32;
            let mut acc_a = 0.0f32;

            for sy in 0..sub {
                for sx in 0..sub {
                    let nx = (x as f32 + (sx as f32 + 0.5) * inv_sub) / size_f;
                    let ny = (y as f32 + (sy as f32 + 0.5) * inv_sub) / size_f;
                    let col = if connected {
                        sample_connected_tray(nx, ny, aa_px, level, charging)
                    } else {
                        sample_disconnected_tray(nx, ny, aa_px)
                    };
                    acc_r += col[0] * col[3];
                    acc_g += col[1] * col[3];
                    acc_b += col[2] * col[3];
                    acc_a += col[3];
                }
            }

            let samples = (sub * sub) as f32;
            let alpha = (acc_a / samples).clamp(0.0, 1.0);
            if alpha > 1e-4 {
                let r = ((acc_r / samples) / alpha).clamp(0.0, 1.0);
                let g = ((acc_g / samples) / alpha).clamp(0.0, 1.0);
                let b = ((acc_b / samples) / alpha).clamp(0.0, 1.0);
                data.push((alpha * 255.0 + 0.5) as u8);
                data.push((r * 255.0 + 0.5) as u8);
                data.push((g * 255.0 + 0.5) as u8);
                data.push((b * 255.0 + 0.5) as u8);
            } else {
                data.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }

    Icon {
        width: size as i32,
        height: size as i32,
        data,
    }
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn coverage(dist: f32, aa_px: f32) -> f32 {
    1.0 - smoothstep(-aa_px, aa_px, dist)
}

#[inline]
fn blend_over(dst: [f32; 4], src: [f32; 4]) -> [f32; 4] {
    let sa = src[3];
    let da = dst[3];
    let out_a = sa + da * (1.0 - sa);
    if out_a < 1e-6 {
        return [0.0; 4];
    }
    let inv = 1.0 / out_a;
    [
        (src[0] * sa + dst[0] * da * (1.0 - sa)) * inv,
        (src[1] * sa + dst[1] * da * (1.0 - sa)) * inv,
        (src[2] * sa + dst[2] * da * (1.0 - sa)) * inv,
        out_a,
    ]
}

#[inline]
fn sd_capsule(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32, r: f32) -> f32 {
    let vx = bx - ax;
    let vy = by - ay;
    let wx = px - ax;
    let wy = py - ay;
    let len2 = vx * vx + vy * vy;
    let t = if len2 > 1e-9 {
        ((wx * vx + wy * vy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let dx = wx - t * vx;
    let dy = wy - t * vy;
    (dx * dx + dy * dy).sqrt() - r
}

fn sample_disconnected_tray(nx: f32, ny: f32, aa_px: f32) -> [f32; 4] {
    let mx = (nx - 0.5).abs();
    let d_head = sd_capsule(mx, ny, 0.125, 0.425, 0.210, 0.365, 0.072);
    let d_stem = sd_capsule(mx, ny, 0.238, 0.385, 0.238, 0.785, 0.041);
    let d_pods = d_head.min(d_stem);

    // Open 240-degree orbital halo centered at (0.5, 0.49), open at the bottom
    let dx = nx - 0.5;
    let dy = ny - 0.49;
    let r = (dx * dx + dy * dy).sqrt();
    let ang = dy.atan2(dx);
    let halo_r = 0.365;
    let halo_half_w = 0.036;
    let d_halo = if (ang - std::f32::consts::FRAC_PI_2).abs() >= std::f32::consts::FRAC_PI_3 {
        (r - halo_r).abs() - halo_half_w
    } else {
        let a1 = std::f32::consts::FRAC_PI_6;
        let a2 = 5.0 * std::f32::consts::FRAC_PI_6;
        let d1 = ((nx - (0.5 + halo_r * a1.cos())).powi(2)
            + (ny - (0.49 + halo_r * a1.sin())).powi(2))
        .sqrt();
        let d2 = ((nx - (0.5 + halo_r * a2.cos())).powi(2)
            + (ny - (0.49 + halo_r * a2.sin())).powi(2))
        .sqrt();
        d1.min(d2) - halo_half_w
    };

    // Subtle dark halo keeps the icon legible on both dark and light desktop panels
    let bg_cov = coverage(d_pods.min(d_halo) - 0.024, aa_px);
    let arc_cov = coverage(d_halo, aa_px);
    let pods_cov = coverage(d_pods, aa_px);

    let mut col = [0.0; 4];
    if bg_cov > 0.0 {
        col = blend_over(col, [0.05, 0.07, 0.11, bg_cov * 0.64]);
    }
    if arc_cov > 0.0 {
        col = blend_over(col, [0.98, 0.45, 0.16, arc_cov * 0.92]);
    }
    if pods_cov > 0.0 {
        col = blend_over(col, [0.95, 0.96, 0.99, pods_cov * 0.95]);
    }
    col
}

fn sample_connected_tray(
    nx: f32,
    ny: f32,
    aa_px: f32,
    level: Option<u8>,
    charging: bool,
) -> [f32; 4] {
    let cx = 0.5;
    let cy = 0.5;
    let outer_r = 0.455;
    let inner_r = 0.310;
    let mid_r = (outer_r + inner_r) * 0.5;
    let half_w = (outer_r - inner_r) * 0.5;

    let dx = nx - cx;
    let dy = ny - cy;
    let dist = (dx * dx + dy * dy).sqrt();
    let d_ring = (dist - mid_r).abs() - half_w;

    let ring_halo_cov = coverage(d_ring - 0.025, aa_px);
    let ring_cov = coverage(d_ring, aa_px);

    let pct = level.unwrap_or(0) as f32 / 100.0;
    let arc_rgb = if charging {
        [0.20, 0.80, 0.36]
    } else if pct > 0.40 {
        [0.19, 0.82, 0.35]
    } else if pct > 0.20 {
        [1.00, 0.84, 0.04]
    } else {
        [1.00, 0.27, 0.23]
    };

    let angle = (dy.atan2(dx) + std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU)
        % std::f32::consts::TAU;
    let prog_angle = pct * std::f32::consts::TAU;

    let in_arc = if level.is_some() && pct > 0.0 {
        if pct >= 0.995 || angle <= prog_angle {
            true
        } else {
            let cap0_x = cx;
            let cap0_y = cy - mid_r;
            let cap1_x = cx + mid_r * prog_angle.sin();
            let cap1_y = cy - mid_r * prog_angle.cos();
            let d0 = ((nx - cap0_x).powi(2) + (ny - cap0_y).powi(2)).sqrt();
            let d1 = ((nx - cap1_x).powi(2) + (ny - cap1_y).powi(2)).sqrt();
            d0 <= half_w || d1 <= half_w
        }
    } else {
        false
    };

    let mut col = [0.0; 4];
    if ring_halo_cov > 0.0 {
        col = blend_over(col, [0.06, 0.08, 0.12, ring_halo_cov * 0.48]);
    }
    if ring_cov > 0.0 {
        col = blend_over(col, [0.55, 0.60, 0.68, ring_cov * 0.42]);
        if in_arc {
            col = blend_over(col, [arc_rgb[0], arc_rgb[1], arc_rgb[2], ring_cov]);
        }
    }

    let scale_in = inner_r * 0.74;
    let ix = dx / scale_in;
    let iy = dy / scale_in;
    if charging {
        let d_bolt = sd_lightning(ix, iy) * scale_in;
        let in_halo = coverage(d_bolt - 0.022, aa_px);
        let in_cov = coverage(d_bolt, aa_px);
        if in_halo > 0.0 {
            col = blend_over(col, [0.05, 0.08, 0.10, in_halo * 0.55]);
        }
        if in_cov > 0.0 {
            col = blend_over(col, [0.24, 0.88, 0.42, in_cov]);
        }
    } else if level.is_some() {
        let d_pods = sd_inner_dual_pods(ix, iy) * scale_in;
        let in_halo = coverage(d_pods - 0.022, aa_px);
        let in_cov = coverage(d_pods, aa_px);
        if in_halo > 0.0 {
            col = blend_over(col, [0.05, 0.08, 0.12, in_halo * 0.62]);
        }
        if in_cov > 0.0 {
            col = blend_over(col, [0.97, 0.98, 1.00, in_cov]);
        }
    }

    col
}

#[inline]
fn sd_inner_dual_pods(nx: f32, ny: f32) -> f32 {
    let mx = nx.abs();
    let d_head = sd_capsule(mx, ny, 0.31, -0.13, 0.48, -0.25, 0.16);
    let d_stem = sd_capsule(mx, ny, 0.54, -0.20, 0.54, 0.52, 0.095);
    d_head.min(d_stem)
}

#[inline]
fn sd_lightning(nx: f32, ny: f32) -> f32 {
    let d1 = sd_capsule(nx, ny, 0.14, -0.50, -0.18, 0.04, 0.115);
    let d2 = sd_capsule(nx, ny, -0.18, 0.04, 0.18, -0.04, 0.105);
    let d3 = sd_capsule(nx, ny, 0.18, -0.04, -0.14, 0.50, 0.115);
    d1.min(d2).min(d3)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disconnected_tray_icon_renders_non_empty_argb_with_transparent_corners() {
        for &size in &[24usize, 32, 48, 64] {
            let icon = generate_circular_battery_icon(size, None, false, false);
            assert_eq!(icon.width, size as i32);
            assert_eq!(icon.height, size as i32);
            assert_eq!(icon.data.len(), size * size * 4);
            // Top-left corner pixel must be transparent
            assert_eq!(icon.data[0], 0);
            // Must contain visible non-transparent pixels
            let visible = icon
                .data
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|px| px[0] > 128)
                .count();
            assert!(visible > size, "expected visible tray glyph pixels at size {size}");
        }
    }

    #[test]
    fn connected_tray_icon_renders_battery_and_charging_states() {
        let high = generate_circular_battery_icon(32, Some(85), false, true);
        let low = generate_circular_battery_icon(32, Some(15), false, true);
        let charge = generate_circular_battery_icon(32, Some(50), true, true);

        assert_eq!(high.data.len(), 32 * 32 * 4);
        assert_eq!(low.data.len(), 32 * 32 * 4);
        assert_eq!(charge.data.len(), 32 * 32 * 4);

        // Low battery has strong red pixels (R > G + 80), high has strong green pixels (G > R + 80)
        assert!(low
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[0] > 200 && px[1] > 200 && px[2] < 100));
        assert!(high
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[0] > 200 && px[2] > 180 && px[1] < 100));
        // Charging center pixel (16, 16) is inside the lightning bolt
        let center = &charge.data[(16 * 32 + 16) * 4..(16 * 32 + 16) * 4 + 4];
        assert!(center[0] > 200 && center[2] > center[1]);
    }
}
