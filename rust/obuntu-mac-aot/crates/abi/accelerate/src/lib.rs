//! `Accelerate.framework` for Linux: vDSP (vector, complex, FFT/DFT, biquad), vForce and
//! vImage, implemented natively in Rust with Apple's argument conventions and scaling.

pub mod biquad;
pub mod fft;
pub mod vdsp;
pub mod vforce;
pub mod vimage;

use std::collections::HashMap;

/// Registers every implemented Accelerate symbol (Mach-O names).
pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    macro_rules! table {
        ($($name:literal => $f:path),* $(,)?) => {
            [$(($name, $f as *const () as usize)),*]
        };
    }
    let entries = table![
        "_vDSP_vadd" => vdsp::vdsp_vadd,
        "_vDSP_vsub" => vdsp::vdsp_vsub,
        "_vDSP_vmul" => vdsp::vdsp_vmul,
        "_vDSP_vdiv" => vdsp::vdsp_vdiv,
        "_vDSP_vsadd" => vdsp::vdsp_vsadd,
        "_vDSP_vsmul" => vdsp::vdsp_vsmul,
        "_vDSP_vsmulD" => vdsp::vdsp_vsmul_d,
        "_vDSP_vsdiv" => vdsp::vdsp_vsdiv,
        "_vDSP_vsdivD" => vdsp::vdsp_vsdiv_d,
        "_vDSP_vsma" => vdsp::vdsp_vsma,
        "_vDSP_vsmsma" => vdsp::vdsp_vsmsma,
        "_vDSP_vclr" => vdsp::vdsp_vclr,
        "_vDSP_vclrD" => vdsp::vdsp_vclr_d,
        "_vDSP_vclip" => vdsp::vdsp_vclip,
        "_vDSP_vflt16" => vdsp::vdsp_vflt16,
        "_vDSP_vspdp" => vdsp::vdsp_vspdp,
        "_vDSP_vpythg" => vdsp::vdsp_vpythg,
        "_vDSP_vrampmul" => vdsp::vdsp_vrampmul,
        "_vDSP_vrampmul2" => vdsp::vdsp_vrampmul2,
        "_vDSP_sve" => vdsp::vdsp_sve,
        "_vDSP_svesq" => vdsp::vdsp_svesq,
        "_vDSP_rmsqv" => vdsp::vdsp_rmsqv,
        "_vDSP_maxmgv" => vdsp::vdsp_maxmgv,
        "_vDSP_dotpr" => vdsp::vdsp_dotpr,
        "_vDSP_conv" => vdsp::vdsp_conv,
        "_vDSP_deq22D" => vdsp::vdsp_deq22_d,
        "_vDSP_ctoz" => vdsp::vdsp_ctoz,
        "_vDSP_ctozD" => vdsp::vdsp_ctoz_d,
        "_vDSP_ztoc" => vdsp::vdsp_ztoc,
        "_vDSP_ztocD" => vdsp::vdsp_ztoc_d,
        "_vDSP_zvmags" => vdsp::vdsp_zvmags,
        "_vDSP_zvmagsD" => vdsp::vdsp_zvmags_d,
        "_vDSP_zvmul" => vdsp::vdsp_zvmul,
        "_vDSP_zvma" => vdsp::vdsp_zvma,
        "_vDSP_create_fftsetup" => fft::vdsp_create_fftsetup,
        "_vDSP_create_fftsetupD" => fft::vdsp_create_fftsetup,
        "_vDSP_destroy_fftsetup" => fft::vdsp_destroy_fftsetup,
        "_vDSP_destroy_fftsetupD" => fft::vdsp_destroy_fftsetup,
        "_vDSP_fft_zrip" => fft::vdsp_fft_zrip,
        "_vDSP_fft_zript" => fft::vdsp_fft_zript,
        "_vDSP_fft_zriptD" => fft::vdsp_fft_zript_d,
        "_vDSP_fft_zrop" => fft::vdsp_fft_zrop,
        "_vDSP_DFT_zrop_CreateSetup" => fft::vdsp_dft_zrop_create_setup,
        "_vDSP_DFT_Execute" => fft::vdsp_dft_execute,
        "_vDSP_DFT_DestroySetup" => fft::vdsp_dft_destroy_setup,
        "_vDSP_biquad_CreateSetup" => biquad::vdsp_biquad_create_setup,
        "_vDSP_biquad_DestroySetup" => biquad::vdsp_biquad_destroy_setup,
        "_vDSP_biquad_SetCoefficientsDouble" => biquad::vdsp_biquad_set_coefficients_double,
        "_vDSP_biquad" => biquad::vdsp_biquad,
        "_vDSP_biquadm_CreateSetup" => biquad::vdsp_biquadm_create_setup,
        "_vDSP_biquadm_DestroySetup" => biquad::vdsp_biquadm_destroy_setup,
        "_vDSP_biquadm_ResetState" => biquad::vdsp_biquadm_reset_state,
        "_vDSP_biquadm_SetCoefficientsDouble" => biquad::vdsp_biquadm_set_coefficients_double,
        "_vDSP_biquadm" => biquad::vdsp_biquadm,
        "_vvsqrt" => vforce::vv_sqrt,
        "_vvsqrtf" => vforce::vv_sqrtf,
        "_vvcbrt" => vforce::vv_cbrt,
        "_vvlog" => vforce::vv_log,
        "_vvlogf" => vforce::vv_logf,
        "_vvexpf" => vforce::vv_expf,
        "_vvatan2" => vforce::vv_atan2,
        "_vvatan2f" => vforce::vv_atan2f,
        "_vvsincos" => vforce::vv_sincos,
        "_vvsincosf" => vforce::vv_sincosf,
        "_vImageBuffer_Init" => vimage::vimage_buffer_init,
        "_vImageBufferFill_ARGB8888" => vimage::vimage_buffer_fill_argb8888,
        "_vImageBoxConvolve_ARGB8888" => vimage::vimage_box_convolve_argb8888,
        "_vImageHistogramCalculation_ARGB8888" => vimage::vimage_histogram_calculation_argb8888,
    ];
    syms.extend(entries);
}
