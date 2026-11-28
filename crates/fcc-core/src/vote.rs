use crate::types::MAX_N;

pub fn mid_value(vals: &[i32]) -> Option<i32> {
    let n = vals.len();
    if n == 0 || n > MAX_N {
        return None;
    }
    #[cfg(feature = "mut_mean_vote")]
    {
        let sum: i64 = vals.iter().map(|&v| v as i64).sum();
        Some(sum.div_euclid(n as i64) as i32)
    }
    #[cfg(not(feature = "mut_mean_vote"))]
    {
        let mut s = [0i32; MAX_N];
        s[..n].copy_from_slice(vals);
        s[..n].sort_unstable();
        Some(if n % 2 == 1 { s[n / 2] } else { (s[n / 2 - 1] as i64 + s[n / 2] as i64).div_euclid(2) as i32 })
    }
}

pub fn strict_majority<T: Copy + PartialEq>(votes: &[T]) -> Option<T> {
    votes.iter().find(|&&v| 2 * votes.iter().filter(|&&w| w == v).count() > votes.len()).copied()
}

pub fn ft_midpoint(readings: &[i64]) -> i64 {
    let n = readings.len();
    if n == 0 || n > MAX_N {
        return 0;
    }
    #[cfg(feature = "mut_clock_plain_average")]
    {
        readings.iter().sum::<i64>().div_euclid(n as i64)
    }
    #[cfg(not(feature = "mut_clock_plain_average"))]
    {
        let mut s = [0i64; MAX_N];
        s[..n].copy_from_slice(readings);
        s[..n].sort_unstable();
        let drop = usize::from(n >= 3);
        (s[drop] + s[n - 1 - drop]).div_euclid(2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mid_value_small_cases() {
        assert_eq!(mid_value(&[]), None);
        assert_eq!(mid_value(&[7]), Some(7));
        assert_eq!(mid_value(&[1, 4]), Some(2));
        assert_eq!(mid_value(&[-1, -4]), Some(-3));
        assert_eq!(mid_value(&[9, -100, 3]), Some(3));
        assert_eq!(mid_value(&[9, -100, 3, 5]), Some(4));
    }

    #[test]
    fn majority_requires_more_than_half() {
        assert_eq!(strict_majority(&[1, 1, 2]), Some(1));
        assert_eq!(strict_majority(&[1, 2]), None);
        assert_eq!(strict_majority(&[1, 2, 3]), None);
        assert_eq!(strict_majority(&[5]), Some(5));
        assert_eq!(strict_majority::<u8>(&[]), None);
        assert_eq!(strict_majority(&[1, 1, 2, 2]), None);
    }

    #[test]
    fn midpoint_discards_extremes() {
        assert_eq!(ft_midpoint(&[0, 10, 1_000_000]), 10);
        assert_eq!(ft_midpoint(&[0, 10, 20, -1_000_000]), 5);
        assert_eq!(ft_midpoint(&[0, 10]), 5);
        assert_eq!(ft_midpoint(&[4]), 4);
    }
}
