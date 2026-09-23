#include "collections.h"

static bool gpu_info_adapter(TsGpuValue *value) {
  if (value && value != tsi_null && value->kind == TS_OBJ_GPU && value->type == TSI_GPU_ADAPTER)
    return true;
  tsi_gpu_require(value, TSI_GPU_DEVICE);
  return false;
}

TsArray *ts_gpu_features(TsGpuValue *value) {
  bool adapter = gpu_info_adapter(value);
  WGPUSupportedFeatures supported = WGPU_SUPPORTED_FEATURES_INIT;
  if (adapter) tsi_gpu.AdapterGetFeatures(value->handle.adapter, &supported);
  else tsi_gpu.DeviceGetFeatures(value->handle.device, &supported);
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  for (size_t i = 0; i < supported.featureCount; i++) {
    for (size_t j = 0; j < sizeof(gpu_features) / sizeof(gpu_features[0]); j++) {
      if (supported.features[i] != gpu_features[j].feature) continue;
      ts_store_ptr(ts_array_push_slot(out), ts_str_new_lit(gpu_features[j].name));
      break;
    }
  }
  tsi_gpu.SupportedFeaturesFreeMembers(supported);
  return out;
}

double ts_gpu_limit(TsGpuValue *value, TsString *name) {
  bool adapter = gpu_info_adapter(value);
  size_t index;
  for (index = 0; index < sizeof(gpu_limits) / sizeof(gpu_limits[0]); index++) {
    if (tsi_gpu_text_is(name, gpu_limits[index].name)) break;
  }
  if (index == sizeof(gpu_limits) / sizeof(gpu_limits[0]))
    tsi_throw_named("TypeError", "Unknown WebGPU limit");
  WGPULimits limits = WGPU_LIMITS_INIT;
  WGPUCompatibilityModeLimits compatibility = WGPU_COMPATIBILITY_MODE_LIMITS_INIT;
  limits.nextInChain = &compatibility.chain;
  WGPUStatus status = adapter ? tsi_gpu.AdapterGetLimits(value->handle.adapter, &limits)
                             : tsi_gpu.DeviceGetLimits(value->handle.device, &limits);
  if (status != WGPUStatus_Success)
    tsi_throw_dom("OperationError", "Cannot read WebGPU limits");
  const char *field = gpu_limits[index].compatibility ? (const char *)&compatibility
                                                   : (const char *)&limits;
  field += gpu_limits[index].offset;
  if (gpu_limits[index].size == sizeof(uint32_t)) {
    uint32_t number;
    memcpy(&number, field, sizeof(number));
    return (double)number;
  }
  uint64_t number;
  memcpy(&number, field, sizeof(number));
  return (double)number;
}

double ts_gpu_adapter_number(TsGpuValue *adapter, double field) {
  tsi_gpu_require(adapter, TSI_GPU_ADAPTER);
  if (field != 0 && field != 1)
    tsi_throw_named("TypeError", "Invalid WebGPU adapter numeric field");
  WGPUAdapterInfo info = WGPU_ADAPTER_INFO_INIT;
  if (tsi_gpu.AdapterGetInfo(adapter->handle.adapter, &info) != WGPUStatus_Success) {
    tsi_gpu.AdapterInfoFreeMembers(info);
    tsi_throw_dom("OperationError", "Cannot read WebGPU adapter information");
  }
  double number = field == 0 ? (double)info.subgroupMinSize : (double)info.subgroupMaxSize;
  tsi_gpu.AdapterInfoFreeMembers(info);
  return number;
}

static const struct {
  const char *name;
  WGPUWGSLLanguageFeatureName feature;
} gpu_wgsl_features[] = {
  {"readonly_and_readwrite_storage_textures", WGPUWGSLLanguageFeatureName_ReadonlyAndReadwriteStorageTextures},
  {"packed_4x8_integer_dot_product", WGPUWGSLLanguageFeatureName_Packed4x8IntegerDotProduct},
  {"unrestricted_pointer_parameters", WGPUWGSLLanguageFeatureName_UnrestrictedPointerParameters},
  {"pointer_composite_access", WGPUWGSLLanguageFeatureName_PointerCompositeAccess},
  {"uniform_buffer_standard_layout", WGPUWGSLLanguageFeatureName_UniformBufferStandardLayout},
  {"subgroup_id", WGPUWGSLLanguageFeatureName_SubgroupId},
  {"texture_and_sampler_let", WGPUWGSLLanguageFeatureName_TextureAndSamplerLet},
  {"subgroup_uniformity", WGPUWGSLLanguageFeatureName_SubgroupUniformity},
  {"texture_formats_tier1", WGPUWGSLLanguageFeatureName_TextureFormatsTier1},
  {"linear_indexing", WGPUWGSLLanguageFeatureName_LinearIndexing},
  {"immediate_address_space", WGPUWGSLLanguageFeatureName_ImmediateAddressSpace},
  {"buffer_view", WGPUWGSLLanguageFeatureName_BufferView},
  {"swizzle_assignment", WGPUWGSLLanguageFeatureName_SwizzleAssignment},
  {"fragment_depth", WGPUWGSLLanguageFeatureName_FragmentDepth},
};

TsArray *ts_gpu_wgsl_features(TsGpuValue *instance) {
  tsi_gpu_require(instance, TSI_GPU_INSTANCE);
  WGPUSupportedWGSLLanguageFeatures supported = WGPU_SUPPORTED_WGSL_LANGUAGE_FEATURES_INIT;
  tsi_gpu.InstanceGetWGSLLanguageFeatures(instance->handle.instance, &supported);
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  for (size_t i = 0; i < supported.featureCount; i++) {
    for (size_t j = 0; j < sizeof(gpu_wgsl_features) / sizeof(gpu_wgsl_features[0]); j++) {
      if (supported.features[i] != gpu_wgsl_features[j].feature) continue;
      ts_store_ptr(ts_array_push_slot(out), ts_str_new_lit(gpu_wgsl_features[j].name));
      break;
    }
  }
  tsi_gpu.SupportedWGSLLanguageFeaturesFreeMembers(supported);
  return out;
}

// Dawn's node binding answers this from the build target rather than the
// adapter, in `GPU::getPreferredCanvasFormat`.
TsString *ts_gpu_preferred_format(TsGpuValue *instance) {
  tsi_gpu_require(instance, TSI_GPU_INSTANCE);
#if defined(__ANDROID__)
  return ts_str_new_lit("rgba8unorm");
#else
  return ts_str_new_lit("bgra8unorm");
#endif
}
