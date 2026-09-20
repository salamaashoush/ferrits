use std::time::Instant;

struct Rng(u32);

impl Rng {
    fn next(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }

    fn integer(&mut self) -> u128 {
        (u128::from(self.next()) << 96)
            | (u128::from(self.next()) << 64)
            | (u128::from(self.next()) << 32)
            | u128::from(self.next())
    }

    fn component(&mut self) -> f64 {
        (f64::from(self.next() & 65535) - 32768.0) / 4096.0
    }

    fn vector(&mut self) -> Vector3 {
        Vector3 {
            x: self.component(),
            y: self.component(),
            z: self.component(),
        }
    }

    fn matrix(&mut self) -> Matrix {
        let rows: [f64; 16] = std::array::from_fn(|_| self.component());
        Matrix {
            m: std::array::from_fn(|i| rows[(i % 4) * 4 + i / 4]),
        }
    }
}

#[derive(Clone, Copy)]
struct Vector3 {
    x: f64,
    y: f64,
    z: f64,
}

impl Vector3 {
    fn add(self, other: Self) -> Self {
        Self {
            x: self.x + other.x,
            y: self.y + other.y,
            z: self.z + other.z,
        }
    }

    fn scale(self, scale: f64) -> Self {
        Self {
            x: self.x * scale,
            y: self.y * scale,
            z: self.z * scale,
        }
    }

    fn dot(self, other: Self) -> f64 {
        self.x * other.x + self.y * other.y + self.z * other.z
    }
}

#[derive(Clone, Copy)]
struct Matrix {
    m: [f64; 16],
}

impl Matrix {
    fn multiply(self, other: Self) -> Self {
        let a = self.m;
        let b = other.m;
        Self {
            m: std::array::from_fn(|i| {
                let column = (i / 4) * 4;
                let row = i % 4;
                a[column] * b[row]
                    + a[column + 1] * b[row + 4]
                    + a[column + 2] * b[row + 8]
                    + a[column + 3] * b[row + 12]
            }),
        }
    }

    fn sum(self) -> f64 {
        let mut sum = 0.0;
        for i in [0, 4, 8, 12, 1, 5, 9, 13, 2, 6, 10, 14, 3, 7, 11, 15] {
            sum += self.m[i];
        }
        sum
    }
}

struct Corpus {
    integers: Vec<u128>,
    divisors: Vec<u128>,
    vectors: Vec<Vector3>,
    others: Vec<Vector3>,
    matrices: Vec<Matrix>,
    factors: Vec<Matrix>,
    points: Vec<f64>,
    output: Vec<f64>,
}

impl Corpus {
    fn new(seed: u32) -> Self {
        let mut rng = Rng(seed);
        let mut data = Self {
            integers: Vec::new(),
            divisors: Vec::new(),
            vectors: Vec::new(),
            others: Vec::new(),
            matrices: Vec::new(),
            factors: Vec::new(),
            points: vec![0.0; 192],
            output: vec![0.0; 192],
        };
        for _ in 0..1024 {
            data.integers.push(rng.integer());
            data.divisors.push(rng.integer());
            data.vectors.push(rng.vector());
            data.others.push(rng.vector());
            data.matrices.push(rng.matrix());
            data.factors.push(rng.matrix());
        }
        data.integers[0] = 0;
        data.integers[1] = 1;
        data.integers[2] = u128::from(u64::MAX);
        data.integers[3] = u128::MAX;
        data.integers[4] = 1 << 126;
        data.divisors[0] = 0;
        for value in &mut data.points {
            *value = rng.component();
        }
        data
    }
}

fn roots(data: &Corpus, count: u64) -> u64 {
    let mut sum = 0u64;
    for i in 0..count {
        sum = sum.wrapping_add(data.integers[(i & 1023) as usize].isqrt() as u64);
    }
    sum
}

fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        let remainder = a % b;
        a = b;
        b = remainder;
    }
    a
}

fn divisors(data: &Corpus, count: u64) -> u64 {
    let mut sum = 0u64;
    for i in 0..count {
        let index = (i & 1023) as usize;
        sum = sum.wrapping_add(gcd(data.integers[index], data.divisors[index]) as u64);
    }
    sum
}

fn vectors(data: &Corpus, count: u64) -> f64 {
    let mut sum = 0.0;
    for i in 0..count {
        let a = data.vectors[(i & 1023) as usize];
        let b = data.others[(i & 1023) as usize];
        sum += a.scale(0.375).add(b).dot(a.add(b.scale(-0.25)));
    }
    sum
}

fn matrices(data: &Corpus, count: u64) -> f64 {
    let mut sum = 0.0;
    for i in 0..count {
        let index = (i & 1023) as usize;
        sum += data.matrices[index].multiply(data.factors[index]).sum();
    }
    sum
}

fn transform_points3(out: &mut [f64], input: &[f64], matrix: Matrix) {
    assert!(input.len().is_multiple_of(3) && out.len() >= input.len());
    let m = matrix.m;
    for i in (0..input.len()).step_by(3) {
        let x = input[i];
        let y = input[i + 1];
        let z = input[i + 2];
        out[i] = m[0] * x + m[4] * y + m[8] * z + m[12];
        out[i + 1] = m[1] * x + m[5] * y + m[9] * z + m[13];
        out[i + 2] = m[2] * x + m[6] * y + m[10] * z + m[14];
    }
}

fn points(data: &mut Corpus, count: u64) -> f64 {
    let mut sum = 0.0;
    for i in 0..count {
        transform_points3(
            &mut data.output,
            &data.points,
            data.matrices[(i & 1023) as usize],
        );
        for value in &data.output {
            sum += value;
        }
    }
    sum
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(String::as_str).unwrap_or("integer_sqrt");
    let count: u64 = args
        .get(2)
        .map(String::as_str)
        .unwrap_or("100000")
        .parse()
        .unwrap();
    let seed: u32 = args
        .get(3)
        .map(String::as_str)
        .unwrap_or("2654435769")
        .parse()
        .unwrap();
    let phase = args.get(4).map(String::as_str).unwrap_or("check");
    assert!((1..=9007199254740991).contains(&count));
    assert!(phase == "check" || phase == "time");
    let mut data = Corpus::new(seed);
    let start = (phase == "time").then(Instant::now);
    let (integer, floating) = match mode {
        "integer_sqrt" => (roots(&data, count), None),
        "gcd" => (divisors(&data, count), None),
        "vector3" => (0, Some(vectors(&data, count))),
        "matrix" => (0, Some(matrices(&data, count))),
        "transform_points3" => (0, Some(points(&mut data, count))),
        _ => panic!("unknown math workload"),
    };
    let elapsed = start.map(|start| start.elapsed().as_nanos()).unwrap_or(0);
    let checksum = floating.map(f64::to_bits).unwrap_or(integer);
    println!("library {mode} {count} {seed} {checksum} {elapsed} ns");
}
