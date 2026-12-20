# @ferrits/math

Typed scalar, integer and linear algebra in portable TypeScript, shared by
ferrits native programs and JavaScript runtimes, including browsers.

```ts
import { integerSqrt } from "@ferrits/math";

integerSqrt(0n);  // 0n
integerSqrt(15n); // 3n
integerSqrt(16n); // 4n
```

`integerSqrt(n: bigint): bigint` returns the exact floor of the square root.
Its result `r` satisfies `r * r <= n` and `(r + 1n) * (r + 1n) > n`.
Negative inputs throw `RangeError`.

`@ferrits/math/integer` provides exact arbitrary-width `gcd`, `lcm`,
`bitLength`, `isPowerOfTwo`, `nextPowerOfTwo`, `euclideanModulo`,
`floorDivide`, `ceilDivide`, and `modPow`. GCD and LCM are nonnegative;
`gcd(0n, 0n)` and LCM with a zero operand return zero. Bit length rejects
negative values and returns zero for zero. The next power of two is one
for zero and rejects negative values. Euclidean remainders are in
`[0, abs(divisor))`; division rounds toward negative or positive infinity.
Zero divisors throw `RangeError`. Modular exponentiation requires a
nonnegative exponent and positive modulus and is variable-time, not suitable
for secret cryptographic inputs.

`@ferrits/math/fixed` provides `FixedFormat(fractionBits, totalBits = 64)`.
Values are BigInt raw units scaled by `2 ** fractionBits`; arithmetic and
conversion results wrap to the configured signed width. `checked` rejects
overflow and `saturate` clamps raw values instead. Decimal parsing and ratio
conversion use integer arithmetic, without a floating-point intermediate.
Rounding modes are `trunc`, `floor`, `ceil`, `nearest-even`, and `nearest-away`.
Multiplication defaults to floor; division and conversions default to truncation.
Square root rounds down and rejects negative values. Format widths require
safe integers with `0 <= fractionBits < totalBits`.

Adaptive-precision integer refinement increases precision at each step and
finishes with an exact correction. Inputs up to 128 bits use bounded limbs;
larger inputs retain arbitrary precision. Inputs are never silently truncated.
The implementation uses standard TypeScript and BigInt operations, with no
compiler recognition of the algorithm or approximate floating-point root.

`@ferrits/math/linear` provides `Vector2`, `Vector3`, `Vector4`, `Quaternion`,
`Matrix`, `Rectangle`, and scalar helpers `clamp`, `lerp`, `normalize`, `remap`
and `wrap`. Operations return values for chaining; there are no vector
out-parameters. `Quaternion` is the same class as `Vector4`.

Matrix composition retains raymath's order: `a.multiply(b)` applies `a` then
`b` to a point. Quaternion multiplication applies `b` then `a`. Matrix field
names use column-major indices, while constructor arguments follow rows.
`determinant()` and `inverse()` use ordinary f64 arithmetic. Inversion returns
null for nonfinite input, zero or nonfinite computed determinant, or nonfinite
output, including arithmetic overflow or underflow; no epsilon cutoff is used.
Perspective and orthographic matrices are right-handed with OpenGL depth
`[-1, 1]`. Projection parameters must be finite and ordered; perspective also
requires `0 < fovy < PI`, positive aspect, and `0 < near < far`. `lookAt`
accepts non-unit up vectors and rejects degenerate or nonfinite bases.
Invalid projection and view inputs throw `RangeError`.

`@ferrits/math/colors` provides `Color` and the raylib palette. Importing the
root integer module or `linear` does not initialize palette objects. Graphics
code imports these canonical modules directly, with no graphics math copy.

`@ferrits/math/batch` transforms packed triples with `transformPoints3` and
`transformDirections3`, and normalizes them with `normalizeVectors3`.
Inputs and outputs independently support `Float32Array` and `Float64Array`.
Operations allocate no output or scratch arrays. The same view may be both
input and output; overlapping distinct views are rejected. Output must have
space for every input element, and trailing output elements are untouched.
Point transforms are affine, without a perspective divide. Direction
transforms omit translation. Finite vector normalization shares `Vector3`'s
implementation: normal squared lengths use square root and division, while
overflow and subnormal cases scale components before computing the norm.
Zero vectors remain zero. `Vector2` and `Vector4` use the same scale selection.

`@ferrits/math/geometry` provides closed `Bounds3`, `Ray3` and `RayInterval`,
closest-point and squared-distance operations for 2D/3D segments, and exact
BigInt `orient2d`. Bounds and rays snapshot their input vectors; accessors
return copies. Bounds include their boundaries, including tangency. Ray
directions need not be normalized: intervals describe nonnegative parameters,
not distances. Both signs of a zero direction component mean parallel; an
all-zero direction is a stationary point. Plane intersections use
`normal.dot(point) = offset`, returning the whole requested interval for a
coplanar ray. Affine bounds transforms reject perspective matrices.

Geometry rejects nonfinite coordinates, invalid bounds and unrepresentable
intermediate arithmetic with `RangeError`. Floating predicates use ordinary
f64 comparisons without epsilon; they are not exact or conservatively rounded
predicates. `orient2d` is an arbitrary-width integer determinant: positive is
counterclockwise with +y upward, and its magnitude is twice the triangle area.

The package exposes TypeScript source to ferrits and built JavaScript with
declarations to ordinary tooling. Source attribution, adaptation details and
the applicable upstream license are in [NOTICE](NOTICE).
