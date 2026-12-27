// Browsers' zoom stops, in percent.
pub const STOPS: [u32; 11] = [50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200];

// The stop `steps` away from `now`, which need not be one; held at the ends.
pub fn step(now: u32, steps: i32) -> u32 {
    let at = match steps.signum() {
        1 => STOPS.iter().position(|&stop| stop > now).map(|at| at as i32 + steps - 1),
        -1 => STOPS.iter().rposition(|&stop| stop < now).map(|at| at as i32 + steps + 1),
        _ => return 100,
    };
    let last = STOPS.len() as i32 - 1;
    at.map_or(now, |at| STOPS[at.clamp(0, last) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_between_the_stops() {
        assert_eq!(step(100, 1), 110);
        assert_eq!(step(100, -2), 80);
        assert_eq!(step(105, 1), 110);
        assert_eq!(step(105, -1), 100);
        assert_eq!(step(200, 1), 200);
        assert_eq!(step(50, -1), 50);
        assert_eq!(step(175, 5), 200);
        assert_eq!(step(130, 0), 100);
    }
}
