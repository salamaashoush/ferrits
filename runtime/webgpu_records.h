#ifndef TS_WEBGPU_RECORDS_H
#define TS_WEBGPU_RECORDS_H

#include "webgpu.h"

typedef struct {
  double depthOrArrayLayers;
  TsString *dimension;
  TsString *format;
  double height;
  TsString *label;
  double mipLevelCount;
  double sampleCount;
  TsString *textureBindingViewDimension;
  double usage;
  TsArray *viewFormats;
  double width;
} TsRecGPUTextureDescriptorRaw;

typedef struct {
  double arrayLayerCount;
  TsString *aspect;
  double baseArrayLayer;
  double baseMipLevel;
  TsString *dimension;
  TsString *format;
  bool hasArrayLayerCount;
  bool hasMipLevelCount;
  TsString *label;
  double mipLevelCount;
  TsString *swizzle;
  double usage;
} TsRecGPUTextureViewDescriptorRaw;

typedef struct {
  TsString *addressModeU;
  TsString *addressModeV;
  TsString *addressModeW;
  TsString *compare;
  TsString *label;
  double lodMaxClamp;
  double lodMinClamp;
  TsString *magFilter;
  double maxAnisotropy;
  TsString *minFilter;
  TsString *mipmapFilter;
} TsRecGPUSamplerDescriptorRaw;

typedef struct {
  TsString *aspect;
  double mipLevel;
  double originX;
  double originY;
  double originZ;
  TsGpuValue *texture;
} TsRecGPUTextureCopyRaw;

typedef struct {
  TsGpuValue *buffer;
  double bytesPerRow;
  bool hasBytesPerRow;
  bool hasRowsPerImage;
  double offset;
  double rowsPerImage;
  int32_t present;
} TsRecGPUBufferCopyRaw;

typedef struct {
  double depthOrArrayLayers;
  double height;
  double width;
} TsRecGPUExtentRaw;

typedef struct {
  TsString *format;
  double offset;
  double shaderLocation;
} TsRecGPUVertexAttributeRaw;

typedef struct {
  double arrayStride;
  TsArray *attributes;
  TsString *stepMode;
} TsRecGPUVertexBufferLayoutRaw;

typedef struct {
  TsArray *buffers;
  TsArray *constantNames;
  TsArray *constantValues;
  TsString *entryPoint;
  bool hasEntryPoint;
  TsGpuValue *module;
} TsRecGPUVertexStateRaw;

typedef struct {
  TsString *dstFactor;
  TsString *operation;
  TsString *srcFactor;
} TsRecGPUBlendComponentRaw;

typedef struct {
  TsRecGPUBlendComponentRaw *alpha;
  TsRecGPUBlendComponentRaw *color;
} TsRecGPUBlendStateRaw;

typedef struct {
  TsRecGPUBlendStateRaw *blend;
  TsString *format;
  double writeMask;
  int32_t present;
} TsRecGPUColorTargetStateRaw;

typedef struct {
  TsString *colorSpace;
  bool flipY;
  double originX;
  double originY;
  bool premultipliedAlpha;
} TsRecGPUExternalCopyRaw;

typedef struct {
  TsString *message;
  TsString *reason;
} TsRecGPUDeviceLostRaw;

typedef struct {
  TsString *access;
  double binding;
  TsString *bufferType;
  TsString *format;
  bool hasDynamicOffset;
  double kind;
  double minBindingSize;
  bool multisampled;
  TsString *sampleType;
  TsString *samplerType;
  TsString *viewDimension;
  double visibility;
} TsRecGPUBindGroupLayoutEntryRaw;

typedef struct {
  TsArray *constantNames;
  TsArray *constantValues;
  TsString *entryPoint;
  bool hasEntryPoint;
  TsGpuValue *module;
  TsArray *targets;
} TsRecGPUFragmentStateRaw;

typedef struct {
  TsString *cullMode;
  TsString *frontFace;
  TsString *stripIndexFormat;
  TsString *topology;
  bool unclippedDepth;
} TsRecGPUPrimitiveStateRaw;

typedef struct {
  bool alphaToCoverageEnabled;
  double count;
  double mask;
} TsRecGPUMultisampleStateRaw;

typedef struct {
  TsString *compare;
  TsString *depthFailOp;
  TsString *failOp;
  TsString *passOp;
} TsRecGPUStencilFaceStateRaw;

typedef struct {
  double depthBias;
  double depthBiasClamp;
  double depthBiasSlopeScale;
  TsString *depthCompare;
  bool depthWriteEnabled;
  TsString *format;
  bool hasDepthWriteEnabled;
  TsRecGPUStencilFaceStateRaw *stencilBack;
  TsRecGPUStencilFaceStateRaw *stencilFront;
  double stencilReadMask;
  double stencilWriteMask;
} TsRecGPUDepthStencilStateRaw;

typedef struct {
  TsRecGPUDepthStencilStateRaw *depthStencil;
  TsRecGPUFragmentStateRaw *fragment;
  TsString *label;
  TsGpuValue *layout;
  TsRecGPUMultisampleStateRaw *multisample;
  TsRecGPUPrimitiveStateRaw *primitive;
  TsRecGPUVertexStateRaw *vertex;
  int32_t present;
} TsRecGPURenderPipelineDescriptorRaw;

typedef struct {
  double beginningOfPassWriteIndex;
  double endOfPassWriteIndex;
  bool hasBeginning;
  bool hasEnd;
  TsGpuValue *querySet;
} TsRecGPUTimestampWritesRaw;

typedef struct {
  double a;
  double b;
  double g;
  double r;
} TsRecGPUColorRaw;

typedef struct {
  TsRecGPUColorRaw *clearValue;
  double depthSlice;
  bool hasDepthSlice;
  TsString *loadOp;
  TsGpuValue *resolveTarget;
  TsString *storeOp;
  TsGpuValue *view;
  int32_t present;
} TsRecGPURenderPassColorRaw;

typedef struct {
  double depthClearValue;
  TsString *depthLoadOp;
  bool depthReadOnly;
  TsString *depthStoreOp;
  bool hasDepthClearValue;
  double stencilClearValue;
  TsString *stencilLoadOp;
  bool stencilReadOnly;
  TsString *stencilStoreOp;
  TsGpuValue *view;
} TsRecGPURenderPassDepthStencilRaw;

typedef struct {
  TsArray *colorAttachments;
  TsRecGPURenderPassDepthStencilRaw *depthStencilAttachment;
  TsString *label;
  double maxDrawCount;
  TsGpuValue *occlusionQuerySet;
  TsRecGPUTimestampWritesRaw *timestampWrites;
  int32_t present;
} TsRecGPURenderPassDescriptorRaw;

typedef struct {
  TsArray *colorFormats;
  bool depthReadOnly;
  TsString *depthStencilFormat;
  TsString *label;
  double sampleCount;
  bool stencilReadOnly;
} TsRecGPURenderBundleEncoderDescriptorRaw;

typedef struct {
  TsString *alphaMode;
  TsString *colorSpace;
  TsGpuValue *device;
  TsString *format;
  TsString *presentMode;
  TsString *toneMappingMode;
  double usage;
  TsArray *viewFormats;
} TsRecGPUCanvasConfigurationRaw;

typedef struct {
  TsArray *constantNames;
  TsArray *constantValues;
  TsString *entryPoint;
  bool hasEntryPoint;
  TsString *label;
  TsGpuValue *layout;
  TsGpuValue *module;
  int32_t present;
} TsRecGPUComputePipelineDescriptorRaw;

typedef struct {
  double length;
  double lineNum;
  double linePos;
  TsString *message;
  double offset;
  TsString *type;
} TsRecGPUCompilationMessageRaw;

typedef struct {
  TsString *errorMessage;
  TsString *errorReason;
  TsGpuValue *pipeline;
  int32_t present;
} TsRecGPUPipelineResultRaw;

// A presence bit is the field's place in the layout, which is alphabetical:
// `errorMessage`, `errorReason`, then `pipeline`, and the last is written only
// where the pipeline compiled.
#define GPU_PIPELINE_RESULT_PRESENT(pipeline) ((pipeline) ? 7 : 3)

#endif
