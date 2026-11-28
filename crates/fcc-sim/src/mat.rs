#[derive(Clone, Debug, PartialEq)]
pub struct Mat {
    pub r: usize,
    pub c: usize,
    pub d: Vec<f64>,
}

impl Mat {
    pub fn zeros(r: usize, c: usize) -> Mat {
        Mat { r, c, d: vec![0.0; r * c] }
    }
    pub fn eye(n: usize) -> Mat {
        let mut m = Mat::zeros(n, n);
        for i in 0..n {
            m.d[i * n + i] = 1.0;
        }
        m
    }
    pub fn from_rows<const R: usize, const C: usize>(rows: [[f64; C]; R]) -> Mat {
        Mat { r: R, c: C, d: rows.iter().flatten().copied().collect() }
    }
    pub fn diag(v: &[f64]) -> Mat {
        let mut m = Mat::zeros(v.len(), v.len());
        for (i, x) in v.iter().enumerate() {
            m.d[i * v.len() + i] = *x;
        }
        m
    }
    pub fn at(&self, i: usize, j: usize) -> f64 {
        self.d[i * self.c + j]
    }
    pub fn set(&mut self, i: usize, j: usize, v: f64) {
        self.d[i * self.c + j] = v;
    }
    pub fn t(&self) -> Mat {
        let mut m = Mat::zeros(self.c, self.r);
        for i in 0..self.r {
            for j in 0..self.c {
                m.set(j, i, self.at(i, j));
            }
        }
        m
    }
    pub fn mul(&self, o: &Mat) -> Mat {
        assert_eq!(self.c, o.r);
        let mut m = Mat::zeros(self.r, o.c);
        for i in 0..self.r {
            for j in 0..o.c {
                m.set(i, j, (0..self.c).map(|k| self.at(i, k) * o.at(k, j)).sum());
            }
        }
        m
    }
    pub fn add(&self, o: &Mat) -> Mat {
        Mat { r: self.r, c: self.c, d: self.d.iter().zip(&o.d).map(|(a, b)| a + b).collect() }
    }
    pub fn sub(&self, o: &Mat) -> Mat {
        Mat { r: self.r, c: self.c, d: self.d.iter().zip(&o.d).map(|(a, b)| a - b).collect() }
    }
    pub fn scale(&self, k: f64) -> Mat {
        Mat { r: self.r, c: self.c, d: self.d.iter().map(|a| a * k).collect() }
    }
    pub fn max_abs(&self) -> f64 {
        self.d.iter().fold(0.0, |m, x| m.max(x.abs()))
    }

    pub fn inv(&self) -> Mat {
        let n = self.r;
        let mut a = self.clone();
        let mut b = Mat::eye(n);
        for col in 0..n {
            let pivot = (col..n).max_by(|&i, &j| a.at(i, col).abs().total_cmp(&a.at(j, col).abs())).unwrap();
            for j in 0..n {
                let (x, y) = (a.at(col, j), a.at(pivot, j));
                a.set(col, j, y);
                a.set(pivot, j, x);
                let (x, y) = (b.at(col, j), b.at(pivot, j));
                b.set(col, j, y);
                b.set(pivot, j, x);
            }
            let p = a.at(col, col);
            for j in 0..n {
                a.set(col, j, a.at(col, j) / p);
                b.set(col, j, b.at(col, j) / p);
            }
            for i in (0..n).filter(|&i| i != col) {
                let f = a.at(i, col);
                for j in 0..n {
                    a.set(i, j, a.at(i, j) - f * a.at(col, j));
                    b.set(i, j, b.at(i, j) - f * b.at(col, j));
                }
            }
        }
        b
    }

    pub fn expm(&self) -> Mat {
        let squarings = 10;
        let a = self.scale(1.0 / (1u64 << squarings) as f64);
        let mut term = Mat::eye(self.r);
        let mut sum = Mat::eye(self.r);
        for k in 1..=12 {
            term = term.mul(&a).scale(1.0 / k as f64);
            sum = sum.add(&term);
        }
        for _ in 0..squarings {
            sum = sum.mul(&sum);
        }
        sum
    }
}

#[cfg(test)]
mod tests {
    use super::Mat;

    #[test]
    fn inverse_and_exponential() {
        let a = Mat::from_rows([[4.0, 7.0], [2.0, 6.0]]);
        assert!(a.mul(&a.inv()).sub(&Mat::eye(2)).max_abs() < 1e-12);
        let n = Mat::from_rows([[0.0, 3.0], [0.0, 0.0]]);
        assert!(n.expm().sub(&Mat::from_rows([[1.0, 3.0], [0.0, 1.0]])).max_abs() < 1e-12);
        let d = Mat::diag(&[1.0, -2.0]).expm();
        assert!((d.at(0, 0) - 1f64.exp()).abs() < 1e-12 && (d.at(1, 1) - (-2f64).exp()).abs() < 1e-12);
    }
}
