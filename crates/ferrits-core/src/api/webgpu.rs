use std::sync::Arc;
use super::*;

fn error_result(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Arc::new(Ty::Opt(Arc::new(record::ty(r, "GPUErrorResult")?), crate::ty::Nullish::NULL))))
}

fn device_lost(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Arc::new(record::ty(r, "GPUDeviceLostRaw")?)))
}

fn compilation_messages(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Arc::new(Ty::Array(Arc::new(record::ty(r, "GPUCompilationMessageRaw")?)))))
}

fn pipeline_result(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Arc::new(record::ty(r, "GPUPipelineResultRaw")?)))
}

members! {
    "ferrits:webgpu/raw" {
        fn createRenderPipeline(GPUValue, (Rec<GPURenderPipelineDescriptorRaw>)) -> GPUValue = Lower::Rt("ts_gpu_create_render_pipeline", &[At(0), At(1)]);
        fn beginRenderPass(GPUValue, (Rec<GPURenderPassDescriptorRaw>)) -> GPUValue = Lower::Rt("ts_gpu_begin_render_pass", &[At(0), At(1)]);
        fn createRenderBundleEncoder(GPUValue, (Rec<GPURenderBundleEncoderDescriptorRaw>)) -> GPUValue = Lower::Rt("ts_gpu_create_bundle_encoder", &[At(0), At(1)]);
        fn finishBundle(GPUValue, Str) -> GPUValue = Lower::Rt("ts_gpu_finish_bundle", &[At(0), At(1)]);
        fn setRenderPipeline(GPUValue, GPUValue) -> Void = Lower::Rt("ts_gpu_render_set_pipeline", &[At(0), At(1)]);
        fn setRenderBindGroup(GPUValue, Num, (Null<GPUValue>), (Prim<U32>), Num, Num, Bool) -> Void = Lower::Rt("ts_gpu_render_set_group", &[At(0), At(1), At(2), At(3), At(4), At(5), At(6)]);
        fn setVertexBuffer(GPUValue, Num, (Null<GPUValue>), Num, Num, Bool) -> Void = Lower::Rt("ts_gpu_render_vertex", &[At(0), At(1), At(2), At(3), At(4), At(5)]);
        fn setIndexBuffer(GPUValue, GPUValue, Str, Num, Num, Bool) -> Void = Lower::Rt("ts_gpu_render_index", &[At(0), At(1), At(2), At(3), At(4), At(5)]);
        fn draw(GPUValue, Num, Num, Num, Num) -> Void = Lower::Rt("ts_gpu_draw", &[At(0), At(1), At(2), At(3), At(4)]);
        fn drawIndexed(GPUValue, Num, Num, Num, Num, Num) -> Void = Lower::Rt("ts_gpu_draw_indexed", &[At(0), At(1), At(2), At(3), At(4), At(5)]);
        fn drawIndirect(GPUValue, GPUValue, Num, Bool) -> Void = Lower::Rt("ts_gpu_draw_indirect", &[At(0), At(1), At(2), At(3)]);
        fn setViewport(GPUValue, Num, Num, Num, Num, Num, Num) -> Void = Lower::Rt("ts_gpu_viewport", &[At(0), At(1), At(2), At(3), At(4), At(5), At(6)]);
        fn setScissorRect(GPUValue, Num, Num, Num, Num) -> Void = Lower::Rt("ts_gpu_scissor", &[At(0), At(1), At(2), At(3), At(4)]);
        fn setBlendConstant(GPUValue, (Rec<GPUColorRaw>)) -> Void = Lower::Rt("ts_gpu_blend", &[At(0), At(1)]);
        fn setStencilReference(GPUValue, Num) -> Void = Lower::Rt("ts_gpu_stencil", &[At(0), At(1)]);
        fn beginOcclusionQuery(GPUValue, Num) -> Void = Lower::Rt("ts_gpu_occlusion_begin", &[At(0), At(1)]);
        fn endOcclusionQuery(GPUValue) -> Void = Lower::Rt("ts_gpu_occlusion_end", &[At(0)]);
        fn executeBundles(GPUValue, [GPUValue]) -> Void = Lower::Rt("ts_gpu_execute_bundles", &[At(0), At(1)]);
        fn endRenderPass(GPUValue) -> Void = Lower::Rt("ts_gpu_render_end", &[At(0)]);
        fn debug(GPUValue, Num, Str) -> Void = Lower::Rt("ts_gpu_debug", &[At(0), At(1), At(2)]);
        fn clearBuffer(GPUValue, GPUValue, Num, Num, Bool) -> Void = Lower::Rt("ts_gpu_clear_buffer", &[At(0), At(1), At(2), At(3), At(4)]);
        fn createQuerySet(GPUValue, Str, Str, Num) -> GPUValue = Lower::Rt("ts_gpu_create_query", &[At(0), At(1), At(2), At(3)]);
        fn queryType(GPUValue) -> Str = Lower::Rt("ts_gpu_query_type", &[At(0)]);
        fn queryCount(GPUValue) -> Num = Lower::Rt("ts_gpu_query_count", &[At(0)]);
        fn resolveQuerySet(GPUValue, GPUValue, Num, Num, GPUValue, Num) -> Void = Lower::Rt("ts_gpu_resolve_queries", &[At(0), At(1), At(2), At(3), At(4), At(5)]);
        fn createPipelineLayout(GPUValue, Str, [(Null<GPUValue>)], Num) -> GPUValue = Lower::Rt("ts_gpu_create_pipeline_layout", &[At(0), At(1), At(2), At(3)]);
        fn shaderInfo(GPUValue) -> _ from compilation_messages = Lower::Rt("ts_gpu_shader_info", &[At(0), Ops]);
        fn createRenderPipelineAsync(GPUValue, (Rec<GPURenderPipelineDescriptorRaw>)) -> _ from pipeline_result =
            Lower::Rt("ts_gpu_render_pipeline_async", &[At(0), At(1), Ops]);
        fn createComputePipelineAsync(GPUValue, (Rec<GPUComputePipelineDescriptorRaw>)) -> _ from pipeline_result =
            Lower::Rt("ts_gpu_compute_pipeline_async", &[At(0), At(1), Ops]);
        fn features(GPUValue) -> ([Str]) = Lower::Rt("ts_gpu_features", &[At(0)]);
        fn limit(GPUValue, Str) -> Num = Lower::Rt("ts_gpu_limit", &[At(0), At(1)]);
        fn adapterNumber(GPUValue, Num) -> Num = Lower::Rt("ts_gpu_adapter_number", &[At(0), At(1)]);
        fn wgslFeatures(GPUValue) -> ([Str]) = Lower::Rt("ts_gpu_wgsl_features", &[At(0)]);
        fn preferredFormat(GPUValue) -> Str = Lower::Rt("ts_gpu_preferred_format", &[At(0)]);
        fn canvas(GPUValue, Num) -> GPUValue = Lower::Rt("ts_gpu_canvas", &[At(0), At(1)]);
        fn configureCanvas(GPUValue, (Rec<GPUCanvasConfigurationRaw>)) -> Void = Lower::Rt("ts_gpu_canvas_configure", &[At(0), At(1)]);
        fn unconfigureCanvas(GPUValue) -> Void = Lower::Rt("ts_gpu_canvas_unconfigure", &[At(0)]);
        fn canvasGeneration(GPUValue) -> Num = Lower::Rt("ts_gpu_canvas_generation", &[At(0)]);
        fn canvasTexture(GPUValue) -> GPUValue = Lower::Rt("ts_gpu_canvas_texture", &[At(0)]);
        fn instance() -> GPUValue = Lower::Rt("ts_gpu_instance", &[]);
        fn createTexture(GPUValue, (Rec<GPUTextureDescriptorRaw>)) -> GPUValue = Lower::Rt("ts_gpu_create_texture", &[At(0), At(1)]);
        fn createTextureView(GPUValue, (Rec<GPUTextureViewDescriptorRaw>)) -> GPUValue = Lower::Rt("ts_gpu_texture_view", &[At(0), At(1)]);
        fn createSampler(GPUValue, (Rec<GPUSamplerDescriptorRaw>)) -> GPUValue = Lower::Rt("ts_gpu_create_sampler", &[At(0), At(1)]);
        fn textureNumber(GPUValue, Num) -> Num = Lower::Rt("ts_gpu_texture_number", &[At(0), At(1)]);
        fn textureText(GPUValue, Num) -> Str = Lower::Rt("ts_gpu_texture_text", &[At(0), At(1)]);
        fn copyBufferTexture(GPUValue, (Rec<GPUBufferCopyRaw>), (Rec<GPUTextureCopyRaw>), (Rec<GPUExtentRaw>), Bool) -> Void =
            Lower::Rt("ts_gpu_copy_buffer_texture", &[At(0), At(1), At(2), At(3), At(4)]);
        fn copyTexture(GPUValue, (Rec<GPUTextureCopyRaw>), (Rec<GPUTextureCopyRaw>), (Rec<GPUExtentRaw>)) -> Void =
            Lower::Rt("ts_gpu_copy_texture", &[At(0), At(1), At(2), At(3)]);
        fn writeTexture(GPUValue, (Rec<GPUTextureCopyRaw>), ArrayBuffer, Num, Num, (Rec<GPUBufferCopyRaw>), (Rec<GPUExtentRaw>)) -> Void =
            Lower::Rt("ts_gpu_write_texture", &[At(0), At(1), At(2), At(3), At(4), At(5), At(6)]);
        fn writeSharedTexture(GPUValue, (Rec<GPUTextureCopyRaw>), SharedArrayBuffer, Num, Num, (Rec<GPUBufferCopyRaw>), (Rec<GPUExtentRaw>)) -> Void =
            Lower::Rt("ts_gpu_write_texture", &[At(0), At(1), At(2), At(3), At(4), At(5), At(6)]);
        fn requestAdapter(GPUValue, Str, Bool, Str) -> (Promise<(Null<GPUValue>)>) =
            Lower::Rt("ts_gpu_request_adapter", &[At(0), At(1), At(2), At(3), Ops]);
        fn adapterText(GPUValue, Num) -> Str = Lower::Rt("ts_gpu_adapter_text", &[At(0), At(1)]);
        fn adapterFallback(GPUValue) -> Bool = Lower::Rt("ts_gpu_adapter_fallback", &[At(0)]);
        fn requestDevice(GPUValue, Str, [Str], [Str], (Prim<F64>), Str) -> (Promise<GPUValue>) =
            Lower::Rt("ts_gpu_request_device", &[At(0), At(1), At(2), At(3), At(4), At(5)]);
        fn queue(GPUValue) -> GPUValue = Lower::Rt("ts_gpu_queue", &[At(0)]);
        fn setLabel(GPUValue, Str) -> Void = Lower::Rt("ts_gpu_set_label", &[At(0), At(1)]);
        fn destroy(GPUValue) -> Void = Lower::Rt("ts_gpu_destroy", &[At(0)]);
        fn createBuffer(GPUValue, Str, Num, Num, Bool) -> GPUValue =
            Lower::Rt("ts_gpu_create_buffer", &[At(0), At(1), At(2), At(3), At(4)]);
        fn bufferInfo(GPUValue, Num) -> Num = Lower::Rt("ts_gpu_buffer_info", &[At(0), At(1)]);
        fn mapAsync(GPUValue, Num, Num, Num, Bool) -> (Promise<Void>) =
            Lower::Rt("ts_gpu_map_async", &[At(0), At(1), At(2), At(3), At(4)]);
        fn getMappedRange(GPUValue, Num, Num, Bool) -> ArrayBuffer =
            Lower::Rt("ts_gpu_mapped_range", &[At(0), At(1), At(2), At(3)]);
        fn unmap(GPUValue) -> Void = Lower::Rt("ts_gpu_unmap", &[At(0)]);
        fn writeBuffer(GPUValue, GPUValue, Num, ArrayBuffer, Num, Num) -> Void =
            Lower::Rt("ts_gpu_write_buffer", &[At(0), At(1), At(2), At(3), At(4), At(5)]);
        fn writeSharedBuffer(GPUValue, GPUValue, Num, SharedArrayBuffer, Num, Num) -> Void =
            Lower::Rt("ts_gpu_write_buffer", &[At(0), At(1), At(2), At(3), At(4), At(5)]);
        fn createCommandEncoder(GPUValue, Str) -> GPUValue = Lower::Rt("ts_gpu_create_encoder", &[At(0), At(1)]);
        fn copyBufferToBuffer(GPUValue, GPUValue, Num, GPUValue, Num, Num) -> Void =
            Lower::Rt("ts_gpu_copy_buffer", &[At(0), At(1), At(2), At(3), At(4), At(5)]);
        fn finish(GPUValue, Str) -> GPUValue = Lower::Rt("ts_gpu_finish", &[At(0), At(1)]);
        fn submit(GPUValue, [GPUValue]) -> Void = Lower::Rt("ts_gpu_submit", &[At(0), At(1)]);
        fn onSubmittedWorkDone(GPUValue) -> (Promise<Void>) = Lower::Rt("ts_gpu_work_done", &[At(0)]);
        fn pushErrorScope(GPUValue, Str) -> Void = Lower::Rt("ts_gpu_push_error_scope", &[At(0), At(1)]);
        fn popErrorScope(GPUValue) -> _ from error_result = Lower::Rt("ts_gpu_pop_error_scope", &[At(0), Ops]);
        fn createShaderModule(GPUValue, Str, Str) -> GPUValue = Lower::Rt("ts_gpu_create_shader", &[At(0), At(1), At(2)]);
        fn createComputePipeline(GPUValue, Str, GPUValue, Str, Bool, [Str], (Prim<F64>), (Opt<GPUValue>)) -> GPUValue =
            Lower::Rt("ts_gpu_create_compute_pipeline", &[At(0), At(1), At(2), At(3), At(4), At(5), At(6), At(7)]);
        fn getBindGroupLayout(GPUValue, Num) -> GPUValue = Lower::Rt("ts_gpu_bind_group_layout", &[At(0), At(1)]);
        fn importExternalTexture(GPUValue, JsValue, Str, Str) -> GPUValue =
            Lower::Rt("ts_gpu_import_external_texture", &[At(0), At(1), At(2), At(3)]);
        fn createExternalTexture(GPUValue, GPUValue, Str, Num, Num, Str) -> GPUValue =
            Lower::Rt("ts_gpu_create_external_texture", &[At(0), At(1), At(2), At(3), At(4), At(5)]);
        fn copyExternalImage(GPUValue, JsValue, (Rec<GPUExternalCopyRaw>), (Rec<GPUTextureCopyRaw>), (Rec<GPUExtentRaw>)) -> Void =
            Lower::Rt("ts_gpu_copy_external_image", &[At(0), At(1), At(2), At(3), At(4)]);
        fn setImmediates(GPUValue, Num, ArrayBuffer, Num, Num) -> Void =
            Lower::Rt("ts_gpu_set_immediates", &[At(0), At(1), At(2), At(3), At(4)]);
        fn setSharedImmediates(GPUValue, Num, SharedArrayBuffer, Num, Num) -> Void =
            Lower::Rt("ts_gpu_set_immediates", &[At(0), At(1), At(2), At(3), At(4)]);
        fn onUncapturedError(GPUValue, (Opt<(Fn(Num, Str) -> Void)>)) -> Void =
            Lower::Rt("ts_gpu_on_uncaptured", &[At(0), At(1)]);
        fn deviceLost(GPUValue) -> _ from device_lost = Lower::Rt("ts_gpu_device_lost", &[At(0), Ops]);
        fn createBindGroupLayout(GPUValue, Str, [(Rec<GPUBindGroupLayoutEntryRaw>)]) -> GPUValue =
            Lower::Rt("ts_gpu_create_bind_group_layout", &[At(0), At(1), At(2)]);
        fn createBindGroup(GPUValue, Str, GPUValue, [GPUValue], (Prim<F64>)) -> GPUValue =
            Lower::Rt("ts_gpu_create_bind_group", &[At(0), At(1), At(2), At(3), At(4)]);
        fn beginComputePass(GPUValue, Str, (Opt<(Rec<GPUTimestampWritesRaw>)>)) -> GPUValue = Lower::Rt("ts_gpu_begin_compute_pass", &[At(0), At(1), At(2)]);
        fn setComputePipeline(GPUValue, GPUValue) -> Void = Lower::Rt("ts_gpu_compute_pipeline", &[At(0), At(1)]);
        fn setComputeBindGroup(GPUValue, Num, (Null<GPUValue>), (Prim<U32>), Num, Num, Bool) -> Void =
            Lower::Rt("ts_gpu_compute_group", &[At(0), At(1), At(2), At(3), At(4), At(5), At(6)]);
        fn setBindGroup(GPUValue, Num, (Null<GPUValue>), (Prim<U32>), Num, Num, Bool) -> Void =
            Lower::Rt("ts_gpu_set_bind_group", &[At(0), At(1), At(2), At(3), At(4), At(5), At(6)]);
        fn injectValidationError(GPUValue, Str) -> Void =
            Lower::Rt("ts_gpu_inject_validation_error", &[At(0), At(1)]);
        fn setBindGroupNumbers(GPUValue, Num, (Null<GPUValue>), [Num], Num, Num) -> Void =
            Lower::Rt("ts_gpu_set_bind_group_numbers", &[At(0), At(1), At(2), At(3), At(4), At(5)]);
        fn dispatchWorkgroups(GPUValue, Num, Num, Num) -> Void = Lower::Rt("ts_gpu_dispatch", &[At(0), At(1), At(2), At(3)]);
        fn dispatchWorkgroupsIndirect(GPUValue, GPUValue, Num) -> Void = Lower::Rt("ts_gpu_dispatch_indirect", &[At(0), At(1), At(2)]);
        fn endComputePass(GPUValue) -> Void = Lower::Rt("ts_gpu_compute_end", &[At(0)]);
    }
}
