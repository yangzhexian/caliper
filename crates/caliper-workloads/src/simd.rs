/// Runtime-detected SIMD instruction set architecture for FP64 compute kernels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SimdIsa {
    Avx512f,
    Avx2Fma,
    Scalar,
}

impl SimdIsa {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Avx512f => "avx512f",
            Self::Avx2Fma => "avx2_fma",
            Self::Scalar => "scalar",
        }
    }

    pub fn is_supported(self) -> bool {
        match self {
            Self::Scalar => true,
            #[cfg(target_arch = "x86_64")]
            Self::Avx512f => std::arch::is_x86_feature_detected!("avx512f"),
            #[cfg(target_arch = "x86_64")]
            Self::Avx2Fma => {
                std::arch::is_x86_feature_detected!("avx2")
                    && std::arch::is_x86_feature_detected!("fma")
            }
            #[cfg(not(target_arch = "x86_64"))]
            Self::Avx512f | Self::Avx2Fma => false,
        }
    }

    /// Downgrades to `Scalar` if the requested ISA is not supported on the current CPU.
    pub fn resolve_supported(self) -> Self {
        if self.is_supported() {
            self
        } else {
            Self::Scalar
        }
    }
}

/// Detects the widest FP64 SIMD path supported by the current CPU.
pub fn detect_best_isa() -> SimdIsa {
    if SimdIsa::Avx512f.is_supported() {
        SimdIsa::Avx512f
    } else if SimdIsa::Avx2Fma.is_supported() {
        SimdIsa::Avx2Fma
    } else {
        SimdIsa::Scalar
    }
}

/// Lists all SIMD paths supported by the current CPU, always including `Scalar`.
pub fn supported_isas() -> Vec<SimdIsa> {
    let mut isas = vec![SimdIsa::Scalar];
    if SimdIsa::Avx2Fma.is_supported() {
        isas.push(SimdIsa::Avx2Fma);
    }
    if SimdIsa::Avx512f.is_supported() {
        isas.push(SimdIsa::Avx512f);
    }
    isas
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scalar_is_always_supported_and_best_isa_is_supported() {
        assert!(SimdIsa::Scalar.is_supported());
        let best = detect_best_isa();
        assert!(best.is_supported());
        assert!(supported_isas().contains(&SimdIsa::Scalar));
        assert!(supported_isas().contains(&best));
    }
}
