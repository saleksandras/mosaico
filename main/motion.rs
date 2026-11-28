use core::ffi::{c_int, c_void};
use core::ptr;

// The pinned ESP-Mosaico BSP owns the shared I²C bus and configures the BMI270 at 0x69.
unsafe extern "C" {
    fn bsp_imu_init() -> c_int;
    fn bsp_imu_start(config: *const c_void) -> c_int;
    fn bsp_imu_get_accel(x_g: *mut f32, y_g: *mut f32, z_g: *mut f32) -> c_int;
    fn bsp_imu_deinit() -> c_int;
}

pub(super) fn start() -> Result<(), c_int> {
    let init = unsafe { bsp_imu_init() };
    if init != 0 {
        return Err(init);
    }
    let start = unsafe { bsp_imu_start(ptr::null()) }; // BSP defaults, ±4 g.
    if start != 0 {
        unsafe { bsp_imu_deinit() };
        return Err(start);
    }
    Ok(())
}

pub(super) fn sample() -> Option<[f32; 3]> {
    let [mut x, mut y, mut z] = [0.0; 3];
    (unsafe { bsp_imu_get_accel(&mut x, &mut y, &mut z) } == 0).then_some([x, y, z])
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum Reaction {
    #[default]
    Idle,
    PickedUp,
    Dizzy(u8),
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) struct Pose {
    pub gaze_x: i32,
    pub reaction: Reaction,
}

const REST_MS: u32 = 1_200;
const PICKUP_MS: u32 = 1_100;
const DIZZY_MS: u32 = 2_400;

#[derive(Default)]
pub(super) struct Motion {
    gravity: Option<[f32; 3]>,
    last_sample: Option<u32>,
    flat_since: Option<u32>,
    resting_z: Option<f32>,
    moved_since: Option<u32>,
    shake: Option<Shake>,
    reaction: Option<(Reaction, u32)>,
}

struct Shake {
    axis: usize,
    positive: bool,
    started: u32,
    last_peak: u32,
    reversals: u8,
}

impl Motion {
    pub fn update(&mut self, now: u32, sample: [f32; 3]) -> Pose {
        if self
            .last_sample
            .is_some_and(|last| now.wrapping_sub(last) > 200)
        {
            *self = Self::default();
        }
        self.last_sample = Some(now);
        let gravity = self.gravity.get_or_insert(sample);
        let linear: [f32; 3] = core::array::from_fn(|i| sample[i] - gravity[i]);
        for (g, delta) in gravity.iter_mut().zip(linear) {
            *g += 0.18 * delta;
        }
        // Gravity points toward the lowered edge, opposite the accelerometer's support force.
        let tilt = -gravity[0];
        let travel = ((tilt.abs() - 0.06) / 0.70).clamp(0.0, 1.0);
        let gaze_x = (24.0 * travel * tilt.signum()) as i32;

        let pickup = self.picked_up(now, sample, linear);
        if self.shaken(now, linear) {
            self.reaction = Some((Reaction::Dizzy(0), now));
        } else if pickup && !matches!(self.active_reaction(now), Reaction::Dizzy(_)) {
            self.reaction = Some((Reaction::PickedUp, now));
        }
        Pose {
            gaze_x,
            reaction: self.active_reaction(now),
        }
    }

    fn active_reaction(&mut self, now: u32) -> Reaction {
        if let Some((reaction, start)) = self.reaction {
            let age = now.wrapping_sub(start);
            match reaction {
                Reaction::Dizzy(_) if age < DIZZY_MS => {
                    return Reaction::Dizzy(((age / 90) % 8) as u8);
                }
                Reaction::PickedUp if age < PICKUP_MS => return Reaction::PickedUp,
                _ => self.reaction = None,
            }
        }
        Reaction::Idle
    }

    fn picked_up(&mut self, now: u32, [x, y, z]: [f32; 3], linear: [f32; 3]) -> bool {
        let lateral_squared = x * x + y * y;
        let flat = lateral_squared < 0.25 * 0.25 && (z.abs() - 1.0).abs() < 0.08;
        if flat && linear.iter().all(|a| a.abs() < 0.06) {
            if now.wrapping_sub(*self.flat_since.get_or_insert(now)) >= REST_MS {
                self.resting_z = Some(z);
            }
        } else {
            self.flat_since = None;
        }
        // Once armed, look for sustained upwards acceleration or tipping away from the table.
        let moving = self.resting_z.is_some_and(|rest| {
            let vertical_change = (z - rest) * rest.signum();
            vertical_change > 0.12 || (lateral_squared > 0.32 * 0.32 && vertical_change < -0.04)
        });
        if moving {
            if now.wrapping_sub(*self.moved_since.get_or_insert(now)) >= 80 {
                self.resting_z = None;
                self.moved_since = None;
                return true;
            }
        } else {
            self.moved_since = None;
        }
        false
    }

    fn shaken(&mut self, now: u32, linear: [f32; 3]) -> bool {
        const PEAK_G: f32 = 0.75;
        if self
            .shake
            .as_ref()
            .is_some_and(|s| now.wrapping_sub(s.started) > 650)
        {
            self.shake = None;
        }
        if let Some(s) = &mut self.shake {
            let a = linear[s.axis];
            if a.abs() >= PEAK_G && (a > 0.0) != s.positive && now.wrapping_sub(s.last_peak) >= 70 {
                s.positive = a > 0.0;
                s.last_peak = now;
                s.reversals += 1;
                if s.reversals == 2 {
                    self.shake = None;
                    return true;
                }
            }
        } else {
            let mut axis = 0;
            for i in 1..3 {
                if linear[i].abs() > linear[axis].abs() {
                    axis = i;
                }
            }
            if linear[axis].abs() >= PEAK_G {
                self.shake = Some(Shake {
                    axis,
                    positive: linear[axis] > 0.0,
                    started: now,
                    last_peak: now,
                    reversals: 0,
                });
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: [f32; 3] = [0.0, 0.0, 1.0];

    #[derive(Default)]
    struct Trace {
        now: u32,
        motion: Motion,
    }

    impl Trace {
        fn feed(&mut self, count: usize, sample: [f32; 3]) -> Pose {
            let mut pose = Pose::default();
            for _ in 0..count {
                pose = self.motion.update(self.now, sample);
                self.now = self.now.wrapping_add(40);
            }
            pose
        }
    }

    #[test]
    fn pickup_needs_rest_and_sustained_movement_then_rearms_on_the_table() {
        let mut t = Trace::default();
        let lift = [0.0, 0.0, 1.25];
        let held = [0.0, 0.8, 0.6];
        assert_eq!(t.feed(4, lift).reaction, Reaction::Idle);
        assert_eq!(t.feed(45, TABLE), Pose::default());
        assert_eq!(t.feed(4, [0.45, 0.0, 1.0]).reaction, Reaction::Idle); // slide across the table
        assert_eq!(t.feed(1, lift).reaction, Reaction::Idle); // single bump
        assert_eq!(t.feed(3, TABLE).reaction, Reaction::Idle);
        assert_eq!(t.feed(3, lift).reaction, Reaction::PickedUp);
        assert_eq!(t.feed(35, held).reaction, Reaction::Idle);
        assert_eq!(t.feed(4, lift).reaction, Reaction::Idle);
        t.feed(50, TABLE);
        assert_eq!(t.feed(4, held).reaction, Reaction::PickedUp);
    }

    #[test]
    fn shaking_needs_two_reversals_and_takes_priority_over_pickup() {
        let mut t = Trace {
            now: u32::MAX - 2000,
            ..Trace::default()
        };
        t.feed(40, TABLE);
        assert_eq!(t.feed(3, [0.0, 0.0, 1.3]).reaction, Reaction::PickedUp);
        for x in [1.6, -1.6] {
            assert_eq!(t.feed(3, [x, 0.0, 1.0]).reaction, Reaction::PickedUp);
        }
        assert!(matches!(
            t.feed(3, [1.6, 0.0, 1.0]).reaction,
            Reaction::Dizzy(_)
        ));
        let early = t.feed(1, TABLE).reaction;
        let later = t.feed(5, TABLE).reaction;
        assert!(matches!(later, Reaction::Dizzy(_)) && early != later);
        assert_eq!(t.feed(65, TABLE).reaction, Reaction::Idle);
    }

    #[test]
    fn gaze_has_a_dead_zone_moves_smoothly_and_recenters() {
        let mut t = Trace::default();
        assert_eq!(t.feed(5, [0.03, 1.0, 0.0]), Pose::default());
        let first = t.feed(1, [-0.8, 0.6, 0.0]).gaze_x;
        let tilted = t.feed(30, [-0.8, 0.6, 0.0]);
        assert!(first > 0 && first < tilted.gaze_x);
        assert_eq!(
            tilted,
            Pose {
                gaze_x: 24,
                reaction: Reaction::Idle
            }
        );
        assert_eq!(t.feed(30, [0.8, 0.6, 0.0]).gaze_x, -24);
        assert_eq!(t.feed(30, [0.0, 1.0, 0.0]), Pose::default());
    }

    #[test]
    fn isolated_jolts_and_missing_samples_do_not_combine_into_gestures() {
        let mut t = Trace::default();
        t.feed(40, TABLE);
        for x in [1.6, -1.6, 1.6] {
            assert_eq!(t.feed(1, [x, 0.0, 1.0]).reaction, Reaction::Idle);
            t.feed(20, TABLE);
        }
        t.now += 500;
        assert_eq!(t.feed(6, [0.0, 0.8, 0.6]).reaction, Reaction::Idle);
    }
}
