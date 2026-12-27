//! Calcul sur 8 nombres à la fois : AVX2 si le processeur l'a, sinon Rust ordinaire. Les calculs sont écrits une seule
//! fois, dans `kernels.rs`, pour les deux.

/// Un moyen de calculer sur 8 nombres.
pub trait Simd: Copy {
    type V: Copy;
    fn splat(self, x: f32) -> Self::V;
    fn load(self, x: &[f32; 8]) -> Self::V;
    /// Lit `x[i..i + 8]`.
    ///
    /// # Safety
    /// `i + 8` ne doit pas dépasser la longueur de `x`.
    unsafe fn read(self, x: &[f32], i: usize) -> Self::V;
    fn store(self, v: Self::V, x: &mut [f32; 8]);
    fn add(self, a: Self::V, b: Self::V) -> Self::V;
    fn max(self, a: Self::V, b: Self::V) -> Self::V;
    /// a × b + c
    fn fma(self, a: Self::V, b: Self::V, c: Self::V) -> Self::V;
    /// x si x > 0, sinon x × pente
    fn leaky(self, x: Self::V, slope: Self::V) -> Self::V;
}

/// Un calcul, écrit pour n'importe quel `Simd`.
pub trait Kernel {
    fn run<S: Simd>(self, s: S);
}

#[derive(Clone, Copy)]
pub struct Plain;

macro_rules! each {
    ($i:ident => $e:expr) => {{
        let mut out = [0.0_f32; 8];
        for ($i, o) in out.iter_mut().enumerate() {
            *o = $e;
        }
        out
    }};
}

impl Simd for Plain {
    type V = [f32; 8];
    #[inline(always)]
    fn splat(self, x: f32) -> [f32; 8] {
        [x; 8]
    }
    #[inline(always)]
    fn load(self, x: &[f32; 8]) -> [f32; 8] {
        *x
    }
    #[inline(always)]
    unsafe fn read(self, x: &[f32], i: usize) -> [f32; 8] {
        // SAFETY: garanti par l'appelant ; un tableau de `f32` n'a pas d'autre alignement que celui de `f32`.
        unsafe { *x.as_ptr().add(i).cast() }
    }
    #[inline(always)]
    fn store(self, v: [f32; 8], x: &mut [f32; 8]) {
        *x = v;
    }
    #[inline(always)]
    fn add(self, a: [f32; 8], b: [f32; 8]) -> [f32; 8] {
        each!(i => a[i] + b[i])
    }
    #[inline(always)]
    fn max(self, a: [f32; 8], b: [f32; 8]) -> [f32; 8] {
        each!(i => if a[i] > b[i] { a[i] } else { b[i] })
    }
    #[inline(always)]
    fn fma(self, a: [f32; 8], b: [f32; 8], c: [f32; 8]) -> [f32; 8] {
        each!(i => a[i] * b[i] + c[i])
    }
    #[inline(always)]
    fn leaky(self, x: [f32; 8], slope: [f32; 8]) -> [f32; 8] {
        each!(i => if x[i] > 0.0 { x[i] } else { x[i] * slope[i] })
    }
}

#[cfg(target_arch = "x86_64")]
mod avx {
    use super::{Kernel, Simd};
    use std::arch::x86_64::*;

    /// Preuve que le processeur a AVX2 et FMA : ne s'obtient que par `detect`.
    #[derive(Clone, Copy)]
    pub struct Avx(());

    impl Avx {
        pub fn detect() -> Option<Self> {
            (is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma")).then_some(Self(()))
        }

        pub fn run(self, kernel: impl Kernel) {
            #[target_feature(enable = "avx2,fma")]
            unsafe fn inner(s: Avx, kernel: impl Kernel) {
                kernel.run(s);
            }
            // SAFETY: `self` prouve que le processeur a ces instructions.
            unsafe { inner(self, kernel) }
        }
    }

    // SAFETY (pour tout ce bloc) : `self` prouve que le processeur a ces instructions, et les seuls accès à la mémoire
    // passent par des références à exactement 8 valeurs, ou par `read`, dont l'appelant garantit l'indice.
    #[allow(clippy::undocumented_unsafe_blocks)]
    impl Simd for Avx {
        type V = __m256;
        #[inline(always)]
        fn splat(self, x: f32) -> __m256 {
            unsafe { _mm256_set1_ps(x) }
        }
        #[inline(always)]
        fn load(self, x: &[f32; 8]) -> __m256 {
            unsafe { _mm256_loadu_ps(x.as_ptr()) }
        }
        #[inline(always)]
        unsafe fn read(self, x: &[f32], i: usize) -> __m256 {
            unsafe { _mm256_loadu_ps(x.as_ptr().add(i)) }
        }
        #[inline(always)]
        fn store(self, v: __m256, x: &mut [f32; 8]) {
            unsafe { _mm256_storeu_ps(x.as_mut_ptr(), v) }
        }
        #[inline(always)]
        fn add(self, a: __m256, b: __m256) -> __m256 {
            unsafe { _mm256_add_ps(a, b) }
        }
        #[inline(always)]
        fn max(self, a: __m256, b: __m256) -> __m256 {
            unsafe { _mm256_max_ps(a, b) }
        }
        #[inline(always)]
        fn fma(self, a: __m256, b: __m256, c: __m256) -> __m256 {
            unsafe { _mm256_fmadd_ps(a, b, c) }
        }
        #[inline(always)]
        fn leaky(self, x: __m256, slope: __m256) -> __m256 {
            unsafe { _mm256_blendv_ps(x, _mm256_mul_ps(x, slope), x) }
        }
    }
}

/// Le moyen de calcul choisi pour cette machine.
#[derive(Clone, Copy)]
pub enum Cpu {
    Plain,
    #[cfg(target_arch = "x86_64")]
    Avx(avx::Avx),
}

impl Cpu {
    pub fn detect() -> Self {
        #[cfg(target_arch = "x86_64")]
        if let Some(avx) = avx::Avx::detect() {
            return Self::Avx(avx);
        }
        Self::Plain
    }

    #[inline]
    pub fn run(self, kernel: impl Kernel) {
        match self {
            Self::Plain => kernel.run(Plain),
            #[cfg(target_arch = "x86_64")]
            Self::Avx(avx) => avx.run(kernel),
        }
    }
}
