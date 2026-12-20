use super::*;

members! {
    // The raw half of Web Audio: what `lib/@ferrits/audio/` calls, one line per
    // helper `runtime/audio*.c` exports. The surface a program sees is the
    // standard's, TypeScript over these, the way Canvas 2D is over
    // `ferrits:canvas/raw`: an `AudioNode` is a class holding one of these
    // handles.
    "ferrits:audio/raw" {
        // An `AudioBuffer`'s samples.
        fn dataNew(Num, Num, Num) -> AudioValue =
            Lower::Rt("ts_audio_data_new", &[At(0), At(1), At(2)]);
        fn dataChannels(AudioValue) -> Num = Lower::Rt("ts_audio_data_channels", &[At(0)]);
        fn dataLength(AudioValue) -> Num = Lower::Rt("ts_audio_data_length", &[At(0)]);
        fn dataRate(AudioValue) -> Num = Lower::Rt("ts_audio_data_rate", &[At(0)]);
        fn dataChannel(AudioValue, Num) -> (Prim<F32>) =
            Lower::Rt("ts_audio_data_channel", &[At(0), At(1)]);
        fn dataCopyFrom(AudioValue, (Prim<F32>), Num, Num) -> Void =
            Lower::Rt("ts_audio_data_copy_from", &[At(0), At(1), At(2), At(3)]);
        fn dataCopyTo(AudioValue, (Prim<F32>), Num, Num) -> Void =
            Lower::Rt("ts_audio_data_copy_to", &[At(0), At(1), At(2), At(3)]);

        // `AudioParam`.
        fn paramValue(AudioValue) -> Num = Lower::Rt("ts_audio_param_value", &[At(0)]);
        fn paramDefault(AudioValue) -> Num = Lower::Rt("ts_audio_param_default", &[At(0)]);
        fn paramMin(AudioValue) -> Num = Lower::Rt("ts_audio_param_min", &[At(0)]);
        fn paramMax(AudioValue) -> Num = Lower::Rt("ts_audio_param_max", &[At(0)]);
        fn paramSetValue(AudioValue, Num) -> Void =
            Lower::Rt("ts_audio_param_set_value", &[At(0), At(1)]);
        fn paramInitValue(AudioValue, Num) -> Void =
            Lower::Rt("ts_audio_param_init_value", &[At(0), At(1)]);
        fn paramSetValueAt(AudioValue, Num, Num) -> Void =
            Lower::Rt("ts_audio_param_set_value_at", &[At(0), At(1), At(2)]);
        fn paramRamp(AudioValue, Num, Num, Bool) -> Void =
            Lower::Rt("ts_audio_param_ramp", &[At(0), At(1), At(2), At(3)]);
        fn paramTarget(AudioValue, Num, Num, Num) -> Void =
            Lower::Rt("ts_audio_param_target", &[At(0), At(1), At(2), At(3)]);
        fn paramCurve(AudioValue, (Prim<F32>), Num, Num) -> Void =
            Lower::Rt("ts_audio_param_curve", &[At(0), At(1), At(2), At(3)]);
        fn paramCancel(AudioValue, Num) -> Void = Lower::Rt("ts_audio_param_cancel", &[At(0), At(1)]);
        fn paramHold(AudioValue, Num) -> Void = Lower::Rt("ts_audio_param_hold", &[At(0), At(1)]);
        fn paramRate(AudioValue) -> Num = Lower::Rt("ts_audio_param_rate", &[At(0)]);
        fn paramSetRate(AudioValue, Num) -> Void = Lower::Rt("ts_audio_param_set_rate", &[At(0), At(1)]);

        // `PeriodicWave`.
        fn waveNew(Num, (Prim<F32>), (Prim<F32>), Bool) -> AudioValue =
            Lower::Rt("ts_audio_wave_new", &[At(0), At(1), At(2), At(3)]);

        // What a node's own attributes send.
        fn oscillatorType(AudioValue, Num) -> Void =
            Lower::Rt("ts_audio_oscillator_type", &[At(0), At(1)]);
        fn oscillatorWave(AudioValue, AudioValue) -> Void =
            Lower::Rt("ts_audio_oscillator_wave", &[At(0), At(1)]);
        fn sourceBuffer(AudioValue, (Null<AudioValue>)) -> Void =
            Lower::Rt("ts_audio_source_buffer", &[At(0), At(1)]);
        fn sourceLoop(AudioValue, Bool) -> Void = Lower::Rt("ts_audio_source_loop", &[At(0), At(1)]);
        fn sourceLoopStart(AudioValue, Num) -> Void =
            Lower::Rt("ts_audio_source_loop_start", &[At(0), At(1)]);
        fn sourceLoopEnd(AudioValue, Num) -> Void =
            Lower::Rt("ts_audio_source_loop_end", &[At(0), At(1)]);
        fn biquadType(AudioValue, Num) -> Void = Lower::Rt("ts_audio_biquad_type", &[At(0), At(1)]);
        fn biquadResponse(AudioValue, (Prim<F32>), (Prim<F32>), (Prim<F32>)) -> Void =
            Lower::Rt("ts_audio_biquad_response", &[At(0), At(1), At(2), At(3)]);
        fn iirNew(AudioValue, (Prim<F64>), (Prim<F64>)) -> AudioValue =
            Lower::Rt("ts_audio_iir_new", &[At(0), At(1), At(2)]);
        fn iirResponse(AudioValue, (Prim<F32>), (Prim<F32>), (Prim<F32>)) -> Void =
            Lower::Rt("ts_audio_iir_response", &[At(0), At(1), At(2), At(3)]);
        fn shaperCurve(AudioValue, (Prim<F32>)) -> Void =
            Lower::Rt("ts_audio_shaper_curve", &[At(0), At(1)]);
        fn shaperOversample(AudioValue, Num) -> Void =
            Lower::Rt("ts_audio_shaper_oversample", &[At(0), At(1)]);
        fn compressorReduction(AudioValue) -> Num =
            Lower::Rt("ts_audio_compressor_reduction", &[At(0)]);
        fn decode(AudioValue, (Prim<U8>), Num) -> Bool =
            Lower::Rt("ts_audio_decode", &[At(0), At(1), At(2)]);
        fn decodeTake(AudioValue, Num) -> (Null<AudioValue>) =
            Lower::Rt("ts_audio_decode_take", &[At(0), At(1)]);
        fn scriptBegin(AudioValue, Num, (Null<AudioValue>)) -> Void =
            Lower::Rt("ts_audio_script_begin", &[At(0), At(1), At(2)]);
        fn scriptEnd(AudioValue, Num, (Null<AudioValue>)) -> Void =
            Lower::Rt("ts_audio_script_end", &[At(0), At(1), At(2)]);
        fn deviceClose(AudioValue) -> Void = Lower::Rt("ts_audio_device_close", &[At(0)]);
        fn workletAdd(AudioValue, Str, Num) -> Void =
            Lower::Rt("ts_audio_worklet_add", &[At(0), At(1), At(2)]);
        fn workletNode(AudioValue, Str, Num, Num, (Prim<F64>), (Prim<F64>), (Prim<F64>), [Str], Unknown) -> AudioValue =
            Lower::Rt("ts_audio_worklet_node", &[At(0), At(1), At(2), At(3), At(4), At(5), At(6), At(7), At(8)]);
        fn workletNodePort(AudioValue) -> MessagePort = Lower::Rt("ts_audio_worklet_node_port", &[At(0)]);
        fn workletPort(AudioValue) -> MessagePort = Lower::Rt("ts_audio_worklet_port", &[At(0)]);
        fn workletNodeError(AudioValue) -> Str = Lower::Rt("ts_audio_worklet_node_error", &[At(0)]);
        fn workletProcessorName(AudioValue, Num) -> Str =
            Lower::Rt("ts_audio_worklet_processor_name", &[At(0), At(1)]);
        fn workletProcessorParams(AudioValue, Num, (Prim<F64>)) -> Num =
            Lower::Rt("ts_audio_worklet_processor_params", &[At(0), At(1), At(2)]);
        fn workletProcessorParamName(AudioValue, Num, Num) -> Str =
            Lower::Rt("ts_audio_worklet_processor_param_name", &[At(0), At(1), At(2)]);
        fn workletRegister(Str, [Str], (Prim<F64>)) -> Void =
            Lower::Rt("ts_audio_worklet_register", &[At(0), At(1), At(2)]);
        fn workletOnConstruct((Fn(AudioValue, Str, MessagePort, Unknown) -> Void)) -> Void =
            Lower::Rt("ts_audio_worklet_on_construct", &[At(0)]);
        fn workletBind(AudioValue, (Fn() -> Num)) -> Void =
            Lower::Rt("ts_audio_worklet_bind", &[At(0), At(1)]);
        fn workletFailed(AudioValue, Str) -> Void = Lower::Rt("ts_audio_worklet_failed", &[At(0), At(1)]);
        fn workletOptions(AudioValue, (Prim<F64>)) -> Num = Lower::Rt("ts_audio_worklet_options", &[At(0), At(1)]);
        fn workletOptionKey(AudioValue, Num) -> Str = Lower::Rt("ts_audio_worklet_option_key", &[At(0), At(1)]);
        fn workletShape(AudioValue, (Prim<F64>)) -> Void = Lower::Rt("ts_audio_worklet_shape", &[At(0), At(1)]);
        fn workletInput(AudioValue, Num, Num, (Prim<F32>)) -> Void =
            Lower::Rt("ts_audio_worklet_input", &[At(0), At(1), At(2), At(3)]);
        fn workletParam(AudioValue, Num, (Prim<F32>)) -> Void =
            Lower::Rt("ts_audio_worklet_param", &[At(0), At(1), At(2)]);
        fn workletOutput(AudioValue, Num, Num, (Prim<F32>)) -> Void =
            Lower::Rt("ts_audio_worklet_output", &[At(0), At(1), At(2), At(3)]);
        fn workletRate() -> Num = Lower::Rt("ts_audio_worklet_rate", &[]);
        fn workletQuantum() -> Num = Lower::Rt("ts_audio_worklet_quantum", &[]);
        fn workletFrame() -> Num = Lower::Rt("ts_audio_worklet_frame", &[]);
        fn workletScopePort() -> MessagePort = Lower::Rt("ts_audio_worklet_scope_port", &[]);
        fn pannerSet(AudioValue, Num, Num) -> Void =
            Lower::Rt("ts_audio_panner_set", &[At(0), At(1), At(2)]);
        fn convolverBuffer(AudioValue, (Null<AudioValue>), Bool) -> Void =
            Lower::Rt("ts_audio_convolver_buffer", &[At(0), At(1), At(2)]);
        fn analyserFftSize(AudioValue, Num) -> Bool =
            Lower::Rt("ts_audio_analyser_fft_size", &[At(0), At(1)]);
        fn analyserFloatFrequency(AudioValue, (Prim<F32>), Num, Num) -> Void =
            Lower::Rt("ts_audio_analyser_float_frequency", &[At(0), At(1), At(2), At(3)]);
        fn analyserByteFrequency(AudioValue, (Prim<U8>), Num, Num, Num, Num) -> Void =
            Lower::Rt("ts_audio_analyser_byte_frequency", &[At(0), At(1), At(2), At(3), At(4), At(5)]);
        fn analyserFloatTime(AudioValue, (Prim<F32>)) -> Void =
            Lower::Rt("ts_audio_analyser_float_time", &[At(0), At(1)]);
        fn analyserByteTime(AudioValue, (Prim<U8>)) -> Void =
            Lower::Rt("ts_audio_analyser_byte_time", &[At(0), At(1)]);

        // The hardware.
        fn deviceProbe((Prim<F64>)) -> Bool = Lower::Rt("ts_audio_device_probe", &[At(0)]);
        fn deviceOpen(AudioValue, Num) -> Bool = Lower::Rt("ts_audio_device_open", &[At(0), At(1)]);
        fn deviceList() -> [Str] = Lower::Rt("ts_audio_device_list", &[]);
        fn captureOpen(Num, Num, Num) -> (Null<MediaValue>) =
            Lower::Rt("ts_audio_device_capture_open", &[At(0), At(1), At(2)]);
        fn captureRead(MediaValue, (Prim<F32>)) -> Num =
            Lower::Rt("ts_audio_device_capture_read", &[At(0), At(1)]);
        fn captureClose(MediaValue) -> Void =
            Lower::Rt("ts_audio_device_capture_close", &[At(0)]);
        fn cameraOpen(Num, Num, Num, Num) -> (Null<MediaValue>) =
            Lower::Rt("ts_audio_device_camera_open", &[At(0), At(1), At(2), At(3)]);
        fn cameraRead(MediaValue, (Prim<U8>), (Prim<F64>)) -> Num =
            Lower::Rt("ts_audio_device_camera_read", &[At(0), At(1), At(2)]);
        fn cameraClose(MediaValue) -> Void =
            Lower::Rt("ts_audio_device_camera_close", &[At(0)]);

        // Contexts, nodes and the graph.
        fn dispatcher((Fn() -> Void)) -> Void = Lower::Rt("ts_audio_dispatcher", &[At(0)]);
        fn next((Prim<F64>)) -> Bool = Lower::Rt("ts_audio_next", &[At(0)]);
        fn contextNew(Bool, Num, Num, Num, Num) -> AudioValue =
            Lower::Rt("ts_audio_context_new", &[At(0), At(1), At(2), At(3), At(4)]);
        fn contextId(AudioValue) -> Num = Lower::Rt("ts_audio_context_id", &[At(0)]);
        fn contextRate(AudioValue) -> Num = Lower::Rt("ts_audio_context_rate", &[At(0)]);
        fn contextQuantum(AudioValue) -> Num = Lower::Rt("ts_audio_context_quantum", &[At(0)]);
        fn contextTime(AudioValue) -> Num = Lower::Rt("ts_audio_context_time", &[At(0)]);
        fn contextFrame(AudioValue) -> Num = Lower::Rt("ts_audio_context_frame", &[At(0)]);
        fn contextState(AudioValue) -> Num = Lower::Rt("ts_audio_context_state", &[At(0)]);
        fn contextLatency(AudioValue) -> Num = Lower::Rt("ts_audio_context_latency", &[At(0)]);
        fn contextRequest(AudioValue, Num, Num) -> Void =
            Lower::Rt("ts_audio_context_request", &[At(0), At(1), At(2)]);
        fn sinkNone(AudioValue) -> Void = Lower::Rt("ts_audio_sink_none", &[At(0)]);
        fn offlineStart(AudioValue, AudioValue) -> Void =
            Lower::Rt("ts_audio_offline_start", &[At(0), At(1)]);
        fn offlineClose(AudioValue, Num) -> Void = Lower::Rt("ts_audio_offline_close", &[At(0), At(1)]);
        fn offlineSuspend(AudioValue, Num, Num) -> Void =
            Lower::Rt("ts_audio_offline_suspend", &[At(0), At(1), At(2)]);
        fn offlineResume(AudioValue) -> Void = Lower::Rt("ts_audio_offline_resume", &[At(0)]);
        fn nodeNew(AudioValue, Num, Num, Num, Num) -> AudioValue =
            Lower::Rt("ts_audio_node_new", &[At(0), At(1), At(2), At(3), At(4)]);
        fn destination(AudioValue) -> AudioValue = Lower::Rt("ts_audio_destination", &[At(0)]);
        fn listener(AudioValue) -> AudioValue = Lower::Rt("ts_audio_listener", &[At(0)]);
        fn nodeId(AudioValue) -> Num = Lower::Rt("ts_audio_node_id", &[At(0)]);
        fn nodeInputs(AudioValue) -> Num = Lower::Rt("ts_audio_node_inputs", &[At(0)]);
        fn nodeOutputs(AudioValue) -> Num = Lower::Rt("ts_audio_node_outputs", &[At(0)]);
        fn nodeParam(AudioValue, Num) -> AudioValue = Lower::Rt("ts_audio_node_param", &[At(0), At(1)]);
        fn connect(AudioValue, AudioValue, Num, Num) -> Void =
            Lower::Rt("ts_audio_connect", &[At(0), At(1), At(2), At(3)]);
        fn connectParam(AudioValue, AudioValue, Num) -> Void =
            Lower::Rt("ts_audio_connect_param", &[At(0), At(1), At(2)]);
        fn disconnect(AudioValue, (Null<AudioValue>), Num, Num) -> Void =
            Lower::Rt("ts_audio_disconnect", &[At(0), At(1), At(2), At(3)]);
        fn nodeChannels(AudioValue, Num, Num, Num) -> Void =
            Lower::Rt("ts_audio_node_channels", &[At(0), At(1), At(2), At(3)]);
        fn nodeStart(AudioValue, Num, Num, Num, Bool, Bool) -> Void =
            Lower::Rt("ts_audio_node_start", &[At(0), At(1), At(2), At(3), At(4), At(5)]);
        fn nodeStop(AudioValue, Num) -> Void = Lower::Rt("ts_audio_node_stop", &[At(0), At(1)]);
    }
}
