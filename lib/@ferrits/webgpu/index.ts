import * as raw from "ferrits:webgpu/raw";
import type { GPUFeatureName, GPUPowerPreference, GPUBufferMapState, GPUErrorFilter,
  GPUTextureFormat, GPUTextureDimension, GPUTextureViewDimension, GPUTextureAspect,
  GPUAddressMode, GPUFilterMode, GPUMipmapFilterMode, GPUCompareFunction, GPUAutoLayoutMode,
  GPUPrimitiveTopology, GPUIndexFormat, GPUFrontFace, GPUCullMode, GPUBlendOperation,
  GPUBlendFactor, GPUStencilOperation, GPUVertexFormat, GPUVertexStepMode, GPULoadOp,
  GPUStoreOp, GPUQueryType, GPUCanvasAlphaMode, GPUCanvasToneMappingMode,
  GPUCompilationMessageType, GPUPipelineErrorReason, GPUBufferBindingType,
  GPUSamplerBindingType, GPUTextureSampleType, GPUStorageTextureAccess,
  GPUDeviceLostReason } from "./enums";
export * from "./enums";
export type GPUAllowSharedBufferSource = ArrayBuffer | SharedArrayBuffer | ArrayBufferView;

export interface GPURequestAdapterOptions {
  featureLevel?: string;
  powerPreference?: GPUPowerPreference;
  forceFallbackAdapter?: boolean;
  xrCompatible?: boolean;
}
export interface GPUObjectDescriptorBase { label?: string; }
export interface GPUQueueDescriptor extends GPUObjectDescriptorBase {}
export interface GPUDeviceDescriptor extends GPUObjectDescriptorBase {
  requiredFeatures?: GPUFeatureName[];
  requiredLimits?: Record<string, number | undefined>;
  defaultQueue?: GPUQueueDescriptor;
}
export interface GPUBufferDescriptor extends GPUObjectDescriptorBase {
  size: number;
  usage: number;
  mappedAtCreation?: boolean;
}
export interface GPUCommandEncoderDescriptor extends GPUObjectDescriptorBase {}
export interface GPUCommandBufferDescriptor extends GPUObjectDescriptorBase {}
export interface GPUShaderModuleCompilationHint {
  entryPoint: string;
  layout?: GPUPipelineLayout | GPUAutoLayoutMode;
}
export interface GPUShaderModuleDescriptor extends GPUObjectDescriptorBase {
  code: string;
  compilationHints?: GPUShaderModuleCompilationHint[];
}
export interface GPUProgrammableStage {
  module: GPUShaderModule;
  entryPoint?: string;
  constants?: Record<string, number>;
}
export interface GPUPipelineDescriptorBase extends GPUObjectDescriptorBase {
  layout: GPUPipelineLayout | GPUAutoLayoutMode;
}
export interface GPUComputePipelineDescriptor extends GPUPipelineDescriptorBase {
  compute: GPUProgrammableStage;
}
export interface GPUBufferBinding { buffer: GPUBuffer; offset?: number; size?: number; }
export type GPUBindingResource = GPUSampler | GPUTextureView | GPUExternalTexture | GPUBufferBinding;
export interface GPUBindGroupEntry { binding: number; resource: GPUBindingResource; }
export interface GPUBindGroupDescriptor extends GPUObjectDescriptorBase {
  layout: GPUBindGroupLayout;
  entries: GPUBindGroupEntry[];
}
export interface GPUComputePassDescriptor extends GPUObjectDescriptorBase { timestampWrites?: GPUComputePassTimestampWrites; }
export interface GPUPipelineErrorInit { reason: GPUPipelineErrorReason; }
export type GPUPresentMode = "fifo" | "fifo-relaxed" | "mailbox" | "immediate";
export interface GPUCanvasToneMapping { mode?: GPUCanvasToneMappingMode; }
export interface GPUCanvasConfiguration {
  device: GPUDevice; format: GPUTextureFormat; usage?: number;
  viewFormats?: GPUTextureFormat[]; colorSpace?: "srgb" | "display-p3";
  toneMapping?: GPUCanvasToneMapping; alphaMode?: GPUCanvasAlphaMode;
  presentMode?: GPUPresentMode;
}
// The window a context presents to: `@ferrits/window`'s `Window` is one, and
// the browser bridge resolves the same id to the canvas its host owns.
export interface GPUCanvasTarget { readonly id: number; }
// A canvas that is not a window, whose context draws into a texture of the
// canvas's size that the context makes: `ferrits:canvas`'s `OffscreenCanvas`.
export interface GPUOffscreenCanvasTarget { readonly width: number; readonly height: number; }
export interface GPUBufferBindingLayout {
  type?: GPUBufferBindingType; hasDynamicOffset?: boolean; minBindingSize?: number;
}
export interface GPUSamplerBindingLayout { type?: GPUSamplerBindingType; }
export interface GPUTextureBindingLayout {
  sampleType?: GPUTextureSampleType; viewDimension?: GPUTextureViewDimension; multisampled?: boolean;
}
export interface GPUStorageTextureBindingLayout {
  access?: GPUStorageTextureAccess; format: GPUTextureFormat; viewDimension?: GPUTextureViewDimension;
}
export interface GPUExternalTextureBindingLayout {}
export interface GPUBindGroupLayoutEntry {
  binding: number;
  visibility: number;
  buffer?: GPUBufferBindingLayout;
  sampler?: GPUSamplerBindingLayout;
  texture?: GPUTextureBindingLayout;
  storageTexture?: GPUStorageTextureBindingLayout;
  externalTexture?: GPUExternalTextureBindingLayout;
}
// A DOM object, by the handle every `@ferrits/dom` class carries. The handle's
// type is the page's `JsValue`, which a native build refuses to name at all,
// so the interface says `object` and the two members that read one take the
// handle out inside their own bodies: a program that never imports an
// external texture never mentions the browser.
export interface GPUImageSource { readonly raw: object; }
export interface GPUExternalTextureDescriptor extends GPUObjectDescriptorBase {
  source: GPUCopyExternalImageSource;
  colorSpace?: "srgb" | "display-p3";
}
export interface GPUOrigin2DDict { x?: number; y?: number; }
export type GPUOrigin2D = number[] | GPUOrigin2DDict;
// An image a desktop program can copy into a texture: `ferrits:canvas`'s
// `ImageBitmap`, `ImageData` and `OffscreenCanvas`, plus `ferrits:webcodecs`'s
// `VideoFrame`, each implement this interface. The copy is theirs to make
// because what makes it is Skia, which a program that never draws in two
// dimensions or decodes video never links.
export interface GPUCopyExternalImageSource {
  _externalWidth(): number;
  _externalHeight(): number;
  _copyExternalImage(queue: GPUQueue, copy: GPUExternalImageCopy): void;
}
// A copy the queue has checked, with every coordinate resolved.
export interface GPUExternalImageCopy {
  texture: GPUTexture;
  sourceX: number; sourceY: number;
  width: number; height: number;
  x: number; y: number; z: number;
  mipLevel: number;
  flipY: boolean;
  premultipliedAlpha: boolean;
  displayP3: boolean;
}
export interface GPUCopyExternalImageSourceInfo {
  source: GPUCopyExternalImageSource;
  origin?: GPUOrigin2D;
  flipY?: boolean;
}
export interface GPUCopyExternalImageDestInfo extends GPUTexelCopyTextureInfo {
  colorSpace?: "srgb" | "display-p3";
  premultipliedAlpha?: boolean;
}
export interface GPUBindGroupLayoutDescriptor extends GPUObjectDescriptorBase {
  entries: GPUBindGroupLayoutEntry[];
}
export interface GPUPipelineLayoutDescriptor extends GPUObjectDescriptorBase {
  bindGroupLayouts: (GPUBindGroupLayout | null)[];
  immediateSize?: number;
}
export interface GPUPrimitiveState {
  topology?: GPUPrimitiveTopology; stripIndexFormat?: GPUIndexFormat; frontFace?: GPUFrontFace;
  cullMode?: GPUCullMode; unclippedDepth?: boolean;
}
export interface GPUMultisampleState { count?: number; mask?: number; alphaToCoverageEnabled?: boolean; }
export interface GPUBlendComponent { operation?: GPUBlendOperation; srcFactor?: GPUBlendFactor; dstFactor?: GPUBlendFactor; }
export interface GPUBlendState { color: GPUBlendComponent; alpha: GPUBlendComponent; }
export interface GPUColorTargetState { format: GPUTextureFormat; blend?: GPUBlendState; writeMask?: number; }
export interface GPUStencilFaceState {
  compare?: GPUCompareFunction; failOp?: GPUStencilOperation; depthFailOp?: GPUStencilOperation; passOp?: GPUStencilOperation;
}
export interface GPUDepthStencilState {
  format: GPUTextureFormat; depthWriteEnabled?: boolean; depthCompare?: GPUCompareFunction;
  stencilFront?: GPUStencilFaceState; stencilBack?: GPUStencilFaceState;
  stencilReadMask?: number; stencilWriteMask?: number;
  depthBias?: number; depthBiasSlopeScale?: number; depthBiasClamp?: number;
}
export interface GPUVertexAttribute { format: GPUVertexFormat; offset: number; shaderLocation: number; }
export interface GPUVertexBufferLayout { arrayStride: number; stepMode?: GPUVertexStepMode; attributes: GPUVertexAttribute[]; }
export interface GPUVertexState extends GPUProgrammableStage { buffers?: (GPUVertexBufferLayout | null)[]; }
export interface GPUFragmentState extends GPUProgrammableStage { targets: (GPUColorTargetState | null)[]; }
export interface GPURenderPipelineDescriptor extends GPUPipelineDescriptorBase {
  vertex: GPUVertexState; primitive?: GPUPrimitiveState; depthStencil?: GPUDepthStencilState;
  multisample?: GPUMultisampleState; fragment?: GPUFragmentState;
}
export interface GPUColorDict { r: number; g: number; b: number; a: number; }
export type GPUColor = number[] | GPUColorDict;
export interface GPUComputePassTimestampWrites {
  querySet: GPUQuerySet; beginningOfPassWriteIndex?: number; endOfPassWriteIndex?: number;
}
export interface GPURenderPassTimestampWrites extends GPUComputePassTimestampWrites {}
export interface GPURenderPassColorAttachment {
  view: GPUTexture | GPUTextureView; depthSlice?: number; resolveTarget?: GPUTexture | GPUTextureView;
  clearValue?: GPUColor; loadOp: GPULoadOp; storeOp: GPUStoreOp;
}
export interface GPURenderPassDepthStencilAttachment {
  view: GPUTexture | GPUTextureView; depthClearValue?: number; depthLoadOp?: GPULoadOp;
  depthStoreOp?: GPUStoreOp; depthReadOnly?: boolean; stencilClearValue?: number;
  stencilLoadOp?: GPULoadOp; stencilStoreOp?: GPUStoreOp; stencilReadOnly?: boolean;
}
export interface GPURenderPassDescriptor extends GPUObjectDescriptorBase {
  colorAttachments: (GPURenderPassColorAttachment | null)[];
  depthStencilAttachment?: GPURenderPassDepthStencilAttachment;
  occlusionQuerySet?: GPUQuerySet; timestampWrites?: GPURenderPassTimestampWrites; maxDrawCount?: number;
}
export interface GPURenderPassLayout extends GPUObjectDescriptorBase {
  colorFormats: (GPUTextureFormat | null)[]; depthStencilFormat?: GPUTextureFormat; sampleCount?: number;
}
export interface GPURenderBundleEncoderDescriptor extends GPURenderPassLayout { depthReadOnly?: boolean; stencilReadOnly?: boolean; }
export interface GPURenderBundleDescriptor extends GPUObjectDescriptorBase {}
export interface GPUQuerySetDescriptor extends GPUObjectDescriptorBase { type: GPUQueryType; count: number; }
export interface GPUExtent3DDict { width: number; height?: number; depthOrArrayLayers?: number; }
export type GPUExtent3D = number[] | GPUExtent3DDict;
export interface GPUOrigin3DDict { x?: number; y?: number; z?: number; }
export type GPUOrigin3D = number[] | GPUOrigin3DDict;
export interface GPUTextureDescriptor extends GPUObjectDescriptorBase {
  size: GPUExtent3D;
  mipLevelCount?: number;
  sampleCount?: number;
  dimension?: GPUTextureDimension;
  format: GPUTextureFormat;
  usage: number;
  viewFormats?: GPUTextureFormat[];
  textureBindingViewDimension?: GPUTextureViewDimension;
}
export interface GPUTextureViewDescriptor extends GPUObjectDescriptorBase {
  format?: GPUTextureFormat;
  dimension?: GPUTextureViewDimension;
  usage?: number;
  aspect?: GPUTextureAspect;
  baseMipLevel?: number;
  mipLevelCount?: number;
  baseArrayLayer?: number;
  arrayLayerCount?: number;
  swizzle?: string;
}
export interface GPUSamplerDescriptor extends GPUObjectDescriptorBase {
  addressModeU?: GPUAddressMode;
  addressModeV?: GPUAddressMode;
  addressModeW?: GPUAddressMode;
  magFilter?: GPUFilterMode;
  minFilter?: GPUFilterMode;
  mipmapFilter?: GPUMipmapFilterMode;
  lodMinClamp?: number;
  lodMaxClamp?: number;
  compare?: GPUCompareFunction;
  maxAnisotropy?: number;
}
export interface GPUTexelCopyBufferLayout { offset?: number; bytesPerRow?: number; rowsPerImage?: number; }
export interface GPUTexelCopyBufferInfo extends GPUTexelCopyBufferLayout { buffer: GPUBuffer; }
export interface GPUTexelCopyTextureInfo {
  texture: GPUTexture;
  mipLevel?: number;
  origin?: GPUOrigin3D;
  aspect?: GPUTextureAspect;
}

export const GPUTextureUsage = {
  COPY_SRC: 1, COPY_DST: 2, TEXTURE_BINDING: 4, STORAGE_BINDING: 8,
  RENDER_ATTACHMENT: 16, TRANSIENT_ATTACHMENT: 32,
};

export const GPUBufferUsage = {
  MAP_READ: 0x0001, MAP_WRITE: 0x0002, COPY_SRC: 0x0004, COPY_DST: 0x0008,
  INDEX: 0x0010, VERTEX: 0x0020, UNIFORM: 0x0040, STORAGE: 0x0080,
  INDIRECT: 0x0100, QUERY_RESOLVE: 0x0200,
};
export const GPUMapMode = { READ: 0x0001, WRITE: 0x0002 };
export const GPUColorWrite = { RED: 1, GREEN: 2, BLUE: 4, ALPHA: 8, ALL: 15 };
export const GPUShaderStage = { VERTEX: 1, FRAGMENT: 2, COMPUTE: 4 };

/// The offsets a `setBindGroup` with none hands the runtime, which copies
/// what it is given and keeps nothing, so one empty view serves every call.
const NO_DYNAMIC_OFFSETS = new Uint32Array(0);

function size64(value: number): number {
  const result = Math.trunc(value);
  if (!Number.isFinite(result) || result < 0 || result >= 18446744073709551616)
    throw new TypeError("WebGPU integer is outside the unsigned 64-bit range");
  return result;
}

function size32(value: number): number {
  const result = size64(value);
  if (result > 4294967295) throw new TypeError("WebGPU integer is outside the unsigned 32-bit range");
  return result;
}

function optionalEnum(value: string | undefined): string {
  if (value === "") throw new TypeError("An empty string is not a WebGPU enum value");
  return value ?? "";
}

function finiteFloat(value: number): number {
  const result = Math.fround(value);
  if (!Number.isFinite(result)) throw new TypeError("Expected a finite float");
  return result;
}

function clampU16(value: number): number {
  if (Number.isNaN(value) || value <= 0) return 0;
  if (value >= 65535) return 65535;
  const lower = Math.floor(value);
  const fraction = value - lower;
  return fraction > 0.5 || (fraction === 0.5 && lower % 2 !== 0) ? lower + 1 : lower;
}

function signed32(value: number): number {
  const result = Math.trunc(value);
  if (!Number.isFinite(result) || result < -2147483648 || result > 2147483647)
    throw new TypeError("WebGPU integer is outside the signed 32-bit range");
  return result;
}

function finiteDouble(value: number): number {
  if (!Number.isFinite(value)) throw new TypeError("Expected a finite double");
  return value;
}

function pipelineLayout(value: GPUPipelineLayout | GPUAutoLayoutMode): GPUValue | undefined {
  if (value instanceof GPUPipelineLayout) return value._handle;
  if (value !== "auto") throw new TypeError("Invalid GPUAutoLayoutMode");
  return undefined;
}

type RawPipeline = Parameters<typeof raw.createRenderPipeline>[1];
type RawVertex = RawPipeline["vertex"];
type RawFragment = NonNullable<RawPipeline["fragment"]>;
type RawBlend = NonNullable<NonNullable<RawFragment["targets"][number]>["blend"]>;
type RawDepthStencil = NonNullable<RawPipeline["depthStencil"]>;
type RawPass = Parameters<typeof raw.beginRenderPass>[1];

function computePipeline(descriptor: GPUComputePipelineDescriptor): Parameters<typeof raw.createComputePipelineAsync>[1] {
  const stage = stageValues(descriptor.compute);
  return { label: (descriptor.label ?? "").toWellFormed(), layout: pipelineLayout(descriptor.layout),
    module: stage.module, entryPoint: stage.entryPoint, hasEntryPoint: stage.hasEntryPoint,
    constantNames: stage.constantNames, constantValues: stage.constantValues };
}

function stageValues(stage: GPUProgrammableStage): {
  module: GPUValue; entryPoint: string; hasEntryPoint: boolean; constantNames: string[]; constantValues: Float64Array;
} {
  const names: string[] = [], values: number[] = [];
  const constants = stage.constants;
  if (constants !== undefined) for (const name of Object.keys(constants)) {
    names.push(name.toWellFormed()); values.push(finiteDouble(constants[name]!));
  }
  return { module: stage.module._handle, entryPoint: (stage.entryPoint ?? "").toWellFormed(),
    hasEntryPoint: stage.entryPoint !== undefined, constantNames: names, constantValues: new Float64Array(values) };
}

function vertexState(vertex: GPUVertexState): RawVertex {
  const stage = stageValues(vertex);
  const buffers: RawVertex["buffers"] = [];
  for (const buffer of vertex.buffers ?? []) {
    if (buffer === null) { buffers.push(null); continue; }
    const attributes: NonNullable<RawVertex["buffers"][number]>["attributes"] = [];
    for (const attribute of buffer.attributes) attributes.push({ format: attribute.format,
      offset: size64(attribute.offset), shaderLocation: size32(attribute.shaderLocation) });
    buffers.push({ arrayStride: size64(buffer.arrayStride), attributes, stepMode: buffer.stepMode ?? "vertex" });
  }
  return { buffers, constantNames: stage.constantNames, constantValues: stage.constantValues,
    entryPoint: stage.entryPoint, hasEntryPoint: stage.hasEntryPoint, module: stage.module };
}

function blendComponent(value: GPUBlendComponent): RawBlend["color"] {
  return { operation: value.operation ?? "add", srcFactor: value.srcFactor ?? "one", dstFactor: value.dstFactor ?? "zero" };
}

function fragmentState(fragment: GPUFragmentState | undefined): RawFragment | undefined {
  if (fragment === undefined) return undefined;
  const stage = stageValues(fragment);
  const targets: RawFragment["targets"] = [];
  for (const target of fragment.targets) {
    if (target === null) { targets.push(null); continue; }
    const blend = target.blend;
    targets.push({ blend: blend === undefined ? undefined : { alpha: blendComponent(blend.alpha), color: blendComponent(blend.color) },
      format: target.format, writeMask: size32(target.writeMask ?? 15) });
  }
  return { constantNames: stage.constantNames, constantValues: stage.constantValues,
    entryPoint: stage.entryPoint, hasEntryPoint: stage.hasEntryPoint, module: stage.module, targets };
}

function stencilFace(value: GPUStencilFaceState = {}): RawDepthStencil["stencilFront"] {
  return { compare: value.compare ?? "always", depthFailOp: value.depthFailOp ?? "keep", failOp: value.failOp ?? "keep", passOp: value.passOp ?? "keep" };
}

function depthStencilState(value: GPUDepthStencilState | undefined): RawDepthStencil | undefined {
  if (value === undefined) return undefined;
  return { depthBias: signed32(value.depthBias ?? 0), depthBiasClamp: finiteFloat(value.depthBiasClamp ?? 0),
    depthBiasSlopeScale: finiteFloat(value.depthBiasSlopeScale ?? 0), depthCompare: optionalEnum(value.depthCompare),
    depthWriteEnabled: value.depthWriteEnabled ?? false, format: value.format, hasDepthWriteEnabled: value.depthWriteEnabled !== undefined,
    stencilBack: stencilFace(value.stencilBack), stencilFront: stencilFace(value.stencilFront),
    stencilReadMask: size32(value.stencilReadMask ?? 4294967295), stencilWriteMask: size32(value.stencilWriteMask ?? 4294967295) };
}

function renderPipeline(descriptor: GPURenderPipelineDescriptor): RawPipeline {
  const primitive = descriptor.primitive ?? {};
  const multisample = descriptor.multisample ?? {};
  return { depthStencil: depthStencilState(descriptor.depthStencil), fragment: fragmentState(descriptor.fragment),
    label: (descriptor.label ?? "").toWellFormed(), layout: pipelineLayout(descriptor.layout),
    multisample: { alphaToCoverageEnabled: multisample.alphaToCoverageEnabled ?? false,
      count: size32(multisample.count ?? 1), mask: size32(multisample.mask ?? 4294967295) },
    primitive: { cullMode: primitive.cullMode ?? "none", frontFace: primitive.frontFace ?? "ccw",
      stripIndexFormat: optionalEnum(primitive.stripIndexFormat), topology: primitive.topology ?? "triangle-list",
      unclippedDepth: primitive.unclippedDepth ?? false }, vertex: vertexState(descriptor.vertex) };
}

function colorValue(value: GPUColor): Parameters<typeof raw.setBlendConstant>[1] {
  if (Array.isArray(value)) {
    if (value.length !== 4) throw new TypeError("GPUColor needs four components");
    return { r: finiteDouble(value[0]!), g: finiteDouble(value[1]!), b: finiteDouble(value[2]!), a: finiteDouble(value[3]!) };
  }
  return { r: finiteDouble(value.r), g: finiteDouble(value.g), b: finiteDouble(value.b), a: finiteDouble(value.a) };
}

function attachmentView(value: GPUTexture | GPUTextureView): GPUValue {
  return value instanceof GPUTexture ? value.createView()._handle : value._handle;
}

function timestampWrites(value: GPUComputePassTimestampWrites | undefined): RawPass["timestampWrites"] {
  if (value === undefined) return undefined;
  return { beginningOfPassWriteIndex: size32(value.beginningOfPassWriteIndex ?? 0),
    endOfPassWriteIndex: size32(value.endOfPassWriteIndex ?? 0), hasBeginning: value.beginningOfPassWriteIndex !== undefined,
    hasEnd: value.endOfPassWriteIndex !== undefined, querySet: value.querySet._handle };
}

function renderPass(descriptor: GPURenderPassDescriptor): RawPass {
  const colors: RawPass["colorAttachments"] = [];
  for (const color of descriptor.colorAttachments) {
    if (color === null) { colors.push(null); continue; }
    colors.push({ clearValue: colorValue(color.clearValue ?? [0, 0, 0, 0]), depthSlice: size32(color.depthSlice ?? 0),
      hasDepthSlice: color.depthSlice !== undefined, loadOp: color.loadOp,
      resolveTarget: color.resolveTarget === undefined ? undefined : attachmentView(color.resolveTarget),
      storeOp: color.storeOp, view: attachmentView(color.view) });
  }
  const depth = descriptor.depthStencilAttachment;
  const depthStencil: RawPass["depthStencilAttachment"] = depth === undefined ? undefined : {
    depthClearValue: finiteFloat(depth.depthClearValue ?? 0), depthLoadOp: optionalEnum(depth.depthLoadOp),
    depthReadOnly: depth.depthReadOnly ?? false, depthStoreOp: optionalEnum(depth.depthStoreOp),
    hasDepthClearValue: depth.depthClearValue !== undefined, stencilClearValue: size32(depth.stencilClearValue ?? 0),
    stencilLoadOp: optionalEnum(depth.stencilLoadOp), stencilReadOnly: depth.stencilReadOnly ?? false,
    stencilStoreOp: optionalEnum(depth.stencilStoreOp), view: attachmentView(depth.view),
  };
  return { colorAttachments: colors, depthStencilAttachment: depthStencil,
    label: (descriptor.label ?? "").toWellFormed(), maxDrawCount: size64(descriptor.maxDrawCount ?? 50000000),
    occlusionQuerySet: descriptor.occlusionQuerySet?._handle, timestampWrites: timestampWrites(descriptor.timestampWrites) };
}

// The formats the standard lets `copyExternalImageToTexture` write.
const EXTERNAL_COPY_FORMATS: string[] = [
  "r8unorm", "r16float", "r32float", "rg8unorm", "rg16float", "rg32float", "rgba8unorm",
  "rgba8unorm-srgb", "bgra8unorm", "bgra8unorm-srgb", "rgb10a2unorm", "rgba16float",
  "rgba32float",
];

function extent3D(value: GPUExtent3D): { width: number; height: number; depthOrArrayLayers: number } {
  if (Array.isArray(value)) {
    if (value.length < 1 || value.length > 3) throw new TypeError("GPUExtent3D needs one to three coordinates");
    return { width: size32(value[0]!), height: size32(value[1] ?? 1), depthOrArrayLayers: size32(value[2] ?? 1) };
  }
  return { width: size32(value.width), height: size32(value.height ?? 1), depthOrArrayLayers: size32(value.depthOrArrayLayers ?? 1) };
}

function textureCopy(value: GPUTexelCopyTextureInfo): Parameters<typeof raw.copyTexture>[1] {
  let x = 0, y = 0, z = 0;
  const origin = value.origin;
  if (origin !== undefined) {
    if (Array.isArray(origin)) {
      if (origin.length > 3) throw new TypeError("GPUOrigin3D needs at most three coordinates");
      x = size32(origin[0] ?? 0); y = size32(origin[1] ?? 0); z = size32(origin[2] ?? 0);
    } else { x = size32(origin.x ?? 0); y = size32(origin.y ?? 0); z = size32(origin.z ?? 0); }
  }
  return { aspect: value.aspect ?? "all", mipLevel: size32(value.mipLevel ?? 0),
    originX: x, originY: y, originZ: z, texture: value.texture._handle };
}

function bufferCopy(value: GPUTexelCopyBufferLayout, buffer?: GPUBuffer): Parameters<typeof raw.copyBufferTexture>[1] {
  return { buffer: buffer?._handle, bytesPerRow: size32(value.bytesPerRow ?? 0),
    hasBytesPerRow: value.bytesPerRow !== undefined, hasRowsPerImage: value.rowsPerImage !== undefined,
    offset: size64(value.offset ?? 0), rowsPerImage: size32(value.rowsPerImage ?? 0) };
}

class GPUStringSet {
  private readonly members: Set<string>;

  constructor(names: string[]) { this.members = new Set(names); }
  get size(): number { return this.members.size; }
  has(value: string): boolean { return this.members.has(value); }
  *keys(): IterableIterator<string> { for (const value of this.members) yield value; }
  *values(): IterableIterator<string> { for (const value of this.members) yield value; }
  *entries(): IterableIterator<[string, string]> { for (const value of this.members) yield [value, value]; }
  forEach(callback: (value: string, key: string, parent: GPUStringSet) => void): void {
    for (const value of this.members) callback(value, value, this);
  }
  *[Symbol.iterator](): IterableIterator<string> { for (const value of this.members) yield value; }
}

export class GPUSupportedFeatures extends GPUStringSet {}
export class WGSLLanguageFeatures extends GPUStringSet {}

// Every limit is read through when it is asked for. A program reads a handful
// and the adapter holds the rest, so answering all thirty-six up front would
// be thirty-six calls into Dawn for the two a renderer wants.
export class GPUSupportedLimits {
  constructor(private readonly handle: GPUValue) {}
  get maxTextureDimension1D(): number { return raw.limit(this.handle, "maxTextureDimension1D"); }
  get maxTextureDimension2D(): number { return raw.limit(this.handle, "maxTextureDimension2D"); }
  get maxTextureDimension3D(): number { return raw.limit(this.handle, "maxTextureDimension3D"); }
  get maxTextureArrayLayers(): number { return raw.limit(this.handle, "maxTextureArrayLayers"); }
  get maxBindGroups(): number { return raw.limit(this.handle, "maxBindGroups"); }
  get maxBindGroupsPlusVertexBuffers(): number { return raw.limit(this.handle, "maxBindGroupsPlusVertexBuffers"); }
  get maxImmediateSize(): number { return raw.limit(this.handle, "maxImmediateSize"); }
  get maxBindingsPerBindGroup(): number { return raw.limit(this.handle, "maxBindingsPerBindGroup"); }
  get maxDynamicUniformBuffersPerPipelineLayout(): number { return raw.limit(this.handle, "maxDynamicUniformBuffersPerPipelineLayout"); }
  get maxDynamicStorageBuffersPerPipelineLayout(): number { return raw.limit(this.handle, "maxDynamicStorageBuffersPerPipelineLayout"); }
  get maxSampledTexturesPerShaderStage(): number { return raw.limit(this.handle, "maxSampledTexturesPerShaderStage"); }
  get maxSamplersPerShaderStage(): number { return raw.limit(this.handle, "maxSamplersPerShaderStage"); }
  get maxStorageBuffersPerShaderStage(): number { return raw.limit(this.handle, "maxStorageBuffersPerShaderStage"); }
  get maxStorageBuffersInVertexStage(): number { return raw.limit(this.handle, "maxStorageBuffersInVertexStage"); }
  get maxStorageBuffersInFragmentStage(): number { return raw.limit(this.handle, "maxStorageBuffersInFragmentStage"); }
  get maxStorageTexturesPerShaderStage(): number { return raw.limit(this.handle, "maxStorageTexturesPerShaderStage"); }
  get maxStorageTexturesInVertexStage(): number { return raw.limit(this.handle, "maxStorageTexturesInVertexStage"); }
  get maxStorageTexturesInFragmentStage(): number { return raw.limit(this.handle, "maxStorageTexturesInFragmentStage"); }
  get maxUniformBuffersPerShaderStage(): number { return raw.limit(this.handle, "maxUniformBuffersPerShaderStage"); }
  get maxUniformBufferBindingSize(): number { return raw.limit(this.handle, "maxUniformBufferBindingSize"); }
  get maxStorageBufferBindingSize(): number { return raw.limit(this.handle, "maxStorageBufferBindingSize"); }
  get minUniformBufferOffsetAlignment(): number { return raw.limit(this.handle, "minUniformBufferOffsetAlignment"); }
  get minStorageBufferOffsetAlignment(): number { return raw.limit(this.handle, "minStorageBufferOffsetAlignment"); }
  get maxVertexBuffers(): number { return raw.limit(this.handle, "maxVertexBuffers"); }
  get maxBufferSize(): number { return raw.limit(this.handle, "maxBufferSize"); }
  get maxVertexAttributes(): number { return raw.limit(this.handle, "maxVertexAttributes"); }
  get maxVertexBufferArrayStride(): number { return raw.limit(this.handle, "maxVertexBufferArrayStride"); }
  get maxInterStageShaderVariables(): number { return raw.limit(this.handle, "maxInterStageShaderVariables"); }
  get maxColorAttachments(): number { return raw.limit(this.handle, "maxColorAttachments"); }
  get maxColorAttachmentBytesPerSample(): number { return raw.limit(this.handle, "maxColorAttachmentBytesPerSample"); }
  get maxComputeWorkgroupStorageSize(): number { return raw.limit(this.handle, "maxComputeWorkgroupStorageSize"); }
  get maxComputeInvocationsPerWorkgroup(): number { return raw.limit(this.handle, "maxComputeInvocationsPerWorkgroup"); }
  get maxComputeWorkgroupSizeX(): number { return raw.limit(this.handle, "maxComputeWorkgroupSizeX"); }
  get maxComputeWorkgroupSizeY(): number { return raw.limit(this.handle, "maxComputeWorkgroupSizeY"); }
  get maxComputeWorkgroupSizeZ(): number { return raw.limit(this.handle, "maxComputeWorkgroupSizeZ"); }
  get maxComputeWorkgroupsPerDimension(): number { return raw.limit(this.handle, "maxComputeWorkgroupsPerDimension"); }
}

export class GPUCompilationMessage {
  constructor(readonly message: string, readonly type: GPUCompilationMessageType,
    readonly lineNum: number, readonly linePos: number,
    readonly offset: number, readonly length: number) {}
}

export class GPUCompilationInfo {
  constructor(readonly messages: readonly GPUCompilationMessage[]) {}
}

export class GPUPipelineError extends DOMException {
  readonly reason: GPUPipelineErrorReason;

  constructor(message: string, options: GPUPipelineErrorInit) {
    super(message, "GPUPipelineError");
    this.reason = options.reason;
  }
}

export class GPU {
  private handle: GPUValue | null = null;
  private features: WGSLLanguageFeatures | null = null;

  // Every surface a device presents to has to come from the instance its
  // adapter came from, so the one this answers first is the one it keeps.
  private instance(): GPUValue {
    if (this.handle === null) this.handle = raw.instance();
    return this.handle;
  }

  async requestAdapter(options: GPURequestAdapterOptions = {}): Promise<GPUAdapter | null> {
    const power = options.powerPreference;
    if (power !== undefined && power !== "low-power" && power !== "high-performance")
      throw new TypeError("Invalid GPUPowerPreference");
    // An adapter compatible with WebXR is a session this runtime has no way
    // to be in, so the option is refused rather than answered with an adapter
    // that is not one.
    if (options.xrCompatible === true)
      throw new DOMException("GPURequestAdapterOptions.xrCompatible is not implemented", "NotSupportedError");
    const result = await raw.requestAdapter(this.instance(), power ?? "",
      options.forceFallbackAdapter ?? false, options.featureLevel ?? "core");
    return result === null ? null : new GPUAdapter(result);
  }

  getPreferredCanvasFormat(): GPUTextureFormat {
    return raw.preferredFormat(this.instance()) as GPUTextureFormat;
  }

  get wgslLanguageFeatures(): WGSLLanguageFeatures {
    if (this.features === null) this.features = new WGSLLanguageFeatures(raw.wgslFeatures(this.instance()));
    return this.features;
  }

  getContext(target: GPUCanvasTarget): GPUCanvasContext {
    return new GPUCanvasContext<GPUCanvasTarget>(raw.canvas(this.instance(), target.id), target, null);
  }
}

export class GPUAdapterInfo {
  readonly vendor: string;
  readonly architecture: string;
  readonly device: string;
  readonly description: string;
  readonly isFallbackAdapter: boolean;
  readonly subgroupMinSize: number;
  readonly subgroupMaxSize: number;

  constructor(handle: GPUValue) {
    this.vendor = raw.adapterText(handle, 0);
    this.architecture = raw.adapterText(handle, 1);
    this.device = raw.adapterText(handle, 2);
    this.description = raw.adapterText(handle, 3);
    this.isFallbackAdapter = raw.adapterFallback(handle);
    this.subgroupMinSize = raw.adapterNumber(handle, 0);
    this.subgroupMaxSize = raw.adapterNumber(handle, 1);
  }
}

export class GPUAdapter {
  readonly info: GPUAdapterInfo;
  readonly features: GPUSupportedFeatures;
  readonly limits: GPUSupportedLimits;

  constructor(readonly _handle: GPUValue) {
    this.info = new GPUAdapterInfo(_handle);
    this.features = new GPUSupportedFeatures(raw.features(_handle));
    this.limits = new GPUSupportedLimits(_handle);
  }

  async requestDevice(descriptor: GPUDeviceDescriptor = {}): Promise<GPUDevice> {
    const features: string[] = [];
    for (const feature of descriptor.requiredFeatures ?? []) features.push(feature);
    const names: string[] = [];
    const values: number[] = [];
    const limits = descriptor.requiredLimits;
    if (limits !== undefined) {
      for (const name of Object.keys(limits)) {
        const value = limits[name];
        if (value !== undefined) { names.push(name); values.push(size64(value)); }
      }
    }
    const label = (descriptor.label ?? "").toWellFormed();
    const queueLabel = (descriptor.defaultQueue?.label ?? "").toWellFormed();
    const handle = await raw.requestDevice(this._handle, label, features, names,
      new Float64Array(values), queueLabel);
    return new GPUDevice(handle, label, queueLabel, this.info);
  }
}

export interface GPUUncapturedErrorEventInit { error: GPUError; }

export class GPUUncapturedErrorEvent {
  readonly type: string;
  readonly error: GPUError;

  constructor(type: string, init: GPUUncapturedErrorEventInit) {
    this.type = type;
    this.error = init.error;
  }
}

export class GPUDeviceLostInfo {
  constructor(readonly reason: GPUDeviceLostReason, readonly message: string) {}
}

export class GPUError {
  constructor(readonly message: string) {}
}
export class GPUValidationError extends GPUError {}
export class GPUOutOfMemoryError extends GPUError {}
export class GPUInternalError extends GPUError {}

function errorOf(kind: number, message: string): GPUError {
  if (kind === 1) return new GPUValidationError(message);
  if (kind === 2) return new GPUOutOfMemoryError(message);
  return new GPUInternalError(message);
}

class GPUObject {
  private objectLabel: string;

  constructor(readonly _handle: GPUValue, label: string) { this.objectLabel = label; }
  get label(): string { return this.objectLabel; }
  set label(value: string) {
    const label = value.toWellFormed();
    raw.setLabel(this._handle, label);
    this.objectLabel = label;
  }
}

class GPUCommands extends GPUObject {
  pushDebugGroup(label: string): void { raw.debug(this._handle, 0, label.toWellFormed()); }
  popDebugGroup(): void { raw.debug(this._handle, 1, ""); }
  insertDebugMarker(label: string): void { raw.debug(this._handle, 2, label.toWellFormed()); }
}

class GPUBindingCommands extends GPUCommands {
  setBindGroup(index: number, bindGroup: GPUBindGroup | null, dynamicOffsets?: number[]): void;
  setBindGroup(index: number, bindGroup: GPUBindGroup | null, dynamicOffsetsData: Uint32Array,
    dynamicOffsetsDataStart: number, dynamicOffsetsDataLength: number): void;
  setImmediates(rangeOffset: number, data: GPUAllowSharedBufferSource,
    dataOffset: number = 0, dataSize?: number): void {
    let storage: ArrayBuffer | SharedArrayBuffer;
    let byteOffset = 0;
    let byteLength = 0;
    let elementSize = 1;
    if (data instanceof ArrayBuffer || data instanceof SharedArrayBuffer) {
      storage = data;
      byteLength = data.byteLength;
    } else {
      if (!ArrayBuffer.isView(data)) throw new TypeError("Expected a BufferSource");
      storage = data.buffer;
      byteOffset = data.byteOffset;
      byteLength = data.byteLength;
      if (data instanceof Int16Array || data instanceof Uint16Array || data instanceof Float16Array)
        elementSize = 2;
      else if (data instanceof Int32Array || data instanceof Uint32Array || data instanceof Float32Array)
        elementSize = 4;
      else if (data instanceof Float64Array || data instanceof BigInt64Array || data instanceof BigUint64Array)
        elementSize = 8;
    }
    if (storage instanceof ArrayBuffer && storage.detached)
      throw new TypeError("Cannot read a detached ArrayBuffer");
    const offset = size64(dataOffset) * elementSize;
    const bytes = dataSize === undefined ? byteLength - offset : size64(dataSize) * elementSize;
    if (offset > byteLength || bytes > byteLength - offset || bytes % 4 !== 0)
      throw new DOMException("Invalid source range for GPUBindingCommandsMixin.setImmediates", "OperationError");
    const at = size32(rangeOffset);
    if (storage instanceof SharedArrayBuffer)
      raw.setSharedImmediates(this._handle, at, storage, byteOffset + offset, bytes);
    else raw.setImmediates(this._handle, at, storage, byteOffset + offset, bytes);
  }
  setBindGroup(index: number, bindGroup: GPUBindGroup | null, dynamicOffsets?: number[] | Uint32Array,
    start: number = 0, length?: number): void {
    const handle = bindGroup === null ? null : bindGroup._handle;
    // Naming no offsets at all is what nearly every call does, and a default
    // of `[]` allocated an array and a view over it on each one. Animometer
    // is twenty thousand of these a frame, where the two allocations were
    // five per cent of the process's cycles.
    if (dynamicOffsets === undefined) {
      raw.setBindGroup(this._handle, index, handle, NO_DYNAMIC_OFFSETS, 0, 0, false);
      return;
    }
    this._withOffsets(index, handle, dynamicOffsets, start, length);
  }

  // The half that converts, kept out of the call above so that one stays
  // small enough to inline: a call naming no offsets is nearly every call,
  // and it pays for this one by being in the same body as it.
  _withOffsets(index: number, handle: GPUValue | null, dynamicOffsets: number[] | Uint32Array,
    start: number, length?: number): void {
    if (dynamicOffsets instanceof Uint32Array) {
      raw.setBindGroup(this._handle, index, handle, dynamicOffsets, start,
        length ?? dynamicOffsets.length, true);
      return;
    }
    // A `number[]` goes to the runtime as it is, and each entry is checked
    // and narrowed to the word Dawn reads there: converting it here was a
    // loop into a `Uint32Array` that the runtime then copied out of.
    raw.setBindGroupNumbers(this._handle, index, handle, dynamicOffsets, start,
      length ?? dynamicOffsets.length);
  }
}

class GPURenderCommands extends GPUBindingCommands {
  override setBindGroup(index: number, bindGroup: GPUBindGroup | null, dynamicOffsets?: number[]): void;
  override setBindGroup(index: number, bindGroup: GPUBindGroup | null, dynamicOffsetsData: Uint32Array,
    dynamicOffsetsDataStart: number, dynamicOffsetsDataLength: number): void;
  override setBindGroup(index: number, bindGroup: GPUBindGroup | null, dynamicOffsets?: number[] | Uint32Array,
    start: number = 0, length?: number): void {
    const handle = bindGroup === null ? null : bindGroup._handle;
    if (dynamicOffsets === undefined) {
      raw.setRenderBindGroup(this._handle, index, handle, NO_DYNAMIC_OFFSETS, 0, 0, false);
      return;
    }
    this._renderWithOffsets(index, handle, dynamicOffsets, start, length);
  }
  private _renderWithOffsets(index: number, handle: GPUValue | null, dynamicOffsets: number[] | Uint32Array,
    start: number, length?: number): void {
    if (dynamicOffsets instanceof Uint32Array) {
      raw.setRenderBindGroup(this._handle, index, handle, dynamicOffsets, start,
        length ?? dynamicOffsets.length, true);
      return;
    }
    raw.setBindGroupNumbers(this._handle, index, handle, dynamicOffsets, start,
      length ?? dynamicOffsets.length);
  }
  setPipeline(pipeline: GPURenderPipeline): void { raw.setRenderPipeline(this._handle, pipeline._handle); }
  setVertexBuffer(slot: number, buffer: GPUBuffer | null, offset: number = 0, size?: number): void {
    raw.setVertexBuffer(this._handle, slot, buffer === null ? null : buffer._handle, offset, size ?? 0, size !== undefined);
  }
  setIndexBuffer(buffer: GPUBuffer, indexFormat: GPUIndexFormat, offset: number = 0, size?: number): void {
    raw.setIndexBuffer(this._handle, buffer._handle, indexFormat, offset, size ?? 0, size !== undefined);
  }
  draw(vertexCount: number, instanceCount: number = 1, firstVertex: number = 0, firstInstance: number = 0): void {
    raw.draw(this._handle, vertexCount, instanceCount, firstVertex, firstInstance);
  }
  drawIndexed(indexCount: number, instanceCount: number = 1, firstIndex: number = 0, baseVertex: number = 0, firstInstance: number = 0): void {
    raw.drawIndexed(this._handle, indexCount, instanceCount, firstIndex, baseVertex, firstInstance);
  }
  drawIndirect(buffer: GPUBuffer, offset: number): void { raw.drawIndirect(this._handle, buffer._handle, offset, false); }
  drawIndexedIndirect(buffer: GPUBuffer, offset: number): void { raw.drawIndirect(this._handle, buffer._handle, offset, true); }
}

export class GPUDevice extends GPUObject {
  readonly queue: GPUQueue;
  readonly features: GPUSupportedFeatures;
  readonly limits: GPUSupportedLimits;
  readonly adapterInfo: GPUAdapterInfo;
  private lostInfo: Promise<GPUDeviceLostInfo> | null = null;
  private errorHandler: ((event: GPUUncapturedErrorEvent) => void) | null = null;
  private readonly errorListeners: ((event: GPUUncapturedErrorEvent) => void)[] = [];

  constructor(handle: GPUValue, label: string, queueLabel: string, adapterInfo: GPUAdapterInfo) {
    super(handle, label);
    this.queue = new GPUQueue(raw.queue(handle), queueLabel);
    this.features = new GPUSupportedFeatures(raw.features(handle));
    this.limits = new GPUSupportedLimits(handle);
    this.adapterInfo = adapterInfo;
  }
  destroy(): void { raw.destroy(this._handle); }
  // One promise a device, which is what `[SameObject]` asks of it, and it
  // settles rather than rejects: a destroyed device is a lost one with a
  // reason of its own.
  get lost(): Promise<GPUDeviceLostInfo> {
    if (this.lostInfo === null) this.lostInfo = this.whenLost();
    return this.lostInfo;
  }
  private async whenLost(): Promise<GPUDeviceLostInfo> {
    const info = await raw.deviceLost(this._handle);
    return new GPUDeviceLostInfo(info.reason as GPUDeviceLostReason, info.message);
  }
  createRenderPipeline(descriptor: GPURenderPipelineDescriptor): GPURenderPipeline {
    const normalized = renderPipeline(descriptor);
    return new GPURenderPipeline(raw.createRenderPipeline(this._handle, normalized), normalized.label);
  }
  async createRenderPipelineAsync(descriptor: GPURenderPipelineDescriptor): Promise<GPURenderPipeline> {
    const normalized = renderPipeline(descriptor);
    const result = await raw.createRenderPipelineAsync(this._handle, normalized);
    if (result.pipeline === undefined)
      throw new GPUPipelineError(result.errorMessage, { reason: result.errorReason as GPUPipelineErrorReason });
    return new GPURenderPipeline(result.pipeline, normalized.label);
  }
  async createComputePipelineAsync(descriptor: GPUComputePipelineDescriptor): Promise<GPUComputePipeline> {
    const normalized = computePipeline(descriptor);
    const result = await raw.createComputePipelineAsync(this._handle, normalized);
    if (result.pipeline === undefined)
      throw new GPUPipelineError(result.errorMessage, { reason: result.errorReason as GPUPipelineErrorReason });
    return new GPUComputePipeline(result.pipeline, normalized.label);
  }
  createRenderBundleEncoder(descriptor: GPURenderBundleEncoderDescriptor): GPURenderBundleEncoder {
    const label = (descriptor.label ?? "").toWellFormed();
    const colorFormats: (string | null)[] = [];
    for (const format of descriptor.colorFormats) colorFormats.push(format);
    return new GPURenderBundleEncoder(raw.createRenderBundleEncoder(this._handle, {
      colorFormats, depthReadOnly: descriptor.depthReadOnly ?? false,
      depthStencilFormat: optionalEnum(descriptor.depthStencilFormat), label,
      sampleCount: size32(descriptor.sampleCount ?? 1), stencilReadOnly: descriptor.stencilReadOnly ?? false,
    }), label);
  }
  createBindGroupLayout(descriptor: GPUBindGroupLayoutDescriptor): GPUBindGroupLayout {
    const label = (descriptor.label ?? "").toWellFormed();
    const entries: Parameters<typeof raw.createBindGroupLayout>[2] = [];
    for (const entry of descriptor.entries) {
      const binding = size32(entry.binding);
      const visibility = size32(entry.visibility);
      const buffer = entry.buffer, sampler = entry.sampler;
      const texture = entry.texture, storage = entry.storageTexture;
      // One resource a binding, which is what the specification says of the
      // five and what the runtime's `kind` carries.
      const given = Number(buffer !== undefined) + Number(sampler !== undefined)
        + Number(texture !== undefined) + Number(storage !== undefined)
        + Number(entry.externalTexture !== undefined);
      if (given !== 1) throw new TypeError("A bind group layout entry names exactly one resource");
      entries.push({
        binding, visibility,
        kind: buffer !== undefined ? 0 : sampler !== undefined ? 1 : texture !== undefined ? 2
          : storage !== undefined ? 3 : 4,
        bufferType: buffer?.type ?? "uniform",
        hasDynamicOffset: buffer?.hasDynamicOffset ?? false,
        minBindingSize: size64(buffer?.minBindingSize ?? 0),
        samplerType: sampler?.type ?? "filtering",
        sampleType: texture?.sampleType ?? "float",
        viewDimension: texture?.viewDimension ?? storage?.viewDimension ?? "2d",
        multisampled: texture?.multisampled ?? false,
        access: storage?.access ?? "write-only",
        format: storage?.format ?? "rgba8unorm",
      });
    }
    return new GPUBindGroupLayout(raw.createBindGroupLayout(this._handle, label, entries), label);
  }
  createPipelineLayout(descriptor: GPUPipelineLayoutDescriptor): GPUPipelineLayout {
    const label = (descriptor.label ?? "").toWellFormed();
    const layouts: (GPUValue | null)[] = [];
    for (const layout of descriptor.bindGroupLayouts) layouts.push(layout === null ? null : layout._handle);
    return new GPUPipelineLayout(raw.createPipelineLayout(this._handle, label, layouts, size32(descriptor.immediateSize ?? 0)), label);
  }
  createQuerySet(descriptor: GPUQuerySetDescriptor): GPUQuerySet {
    const label = (descriptor.label ?? "").toWellFormed();
    return new GPUQuerySet(raw.createQuerySet(this._handle, label, descriptor.type, descriptor.count), label);
  }
  createTexture(descriptor: GPUTextureDescriptor): GPUTexture {
    const label = (descriptor.label ?? "").toWellFormed();
    const size = extent3D(descriptor.size);
    const viewFormats: string[] = [];
    for (const format of descriptor.viewFormats ?? []) viewFormats.push(format);
    const handle = raw.createTexture(this._handle, {
      depthOrArrayLayers: size.depthOrArrayLayers, dimension: descriptor.dimension ?? "2d",
      format: descriptor.format, height: size.height, label,
      mipLevelCount: size32(descriptor.mipLevelCount ?? 1), sampleCount: size32(descriptor.sampleCount ?? 1),
      textureBindingViewDimension: optionalEnum(descriptor.textureBindingViewDimension),
      usage: size32(descriptor.usage), viewFormats, width: size.width,
    });
    return new GPUTexture(handle, label);
  }
  createSampler(descriptor: GPUSamplerDescriptor = {}): GPUSampler {
    const label = (descriptor.label ?? "").toWellFormed();
    return new GPUSampler(raw.createSampler(this._handle, {
      addressModeU: descriptor.addressModeU ?? "clamp-to-edge", addressModeV: descriptor.addressModeV ?? "clamp-to-edge",
      addressModeW: descriptor.addressModeW ?? "clamp-to-edge", compare: optionalEnum(descriptor.compare), label,
      lodMaxClamp: finiteFloat(descriptor.lodMaxClamp ?? 32), lodMinClamp: finiteFloat(descriptor.lodMinClamp ?? 0),
      magFilter: descriptor.magFilter ?? "nearest", maxAnisotropy: clampU16(descriptor.maxAnisotropy ?? 1),
      minFilter: descriptor.minFilter ?? "nearest", mipmapFilter: descriptor.mipmapFilter ?? "nearest",
    }), label);
  }
  createBuffer(descriptor: GPUBufferDescriptor): GPUBuffer {
    const label = (descriptor.label ?? "").toWellFormed();
    return new GPUBuffer(raw.createBuffer(this._handle, label, descriptor.size,
      descriptor.usage, descriptor.mappedAtCreation ?? false), label);
  }
  createCommandEncoder(descriptor: GPUCommandEncoderDescriptor = {}): GPUCommandEncoder {
    const label = (descriptor.label ?? "").toWellFormed();
    return new GPUCommandEncoder(raw.createCommandEncoder(this._handle, label), label);
  }
  createShaderModule(descriptor: GPUShaderModuleDescriptor): GPUShaderModule {
    const label = (descriptor.label ?? "").toWellFormed();
    // Dawn's C surface has no hints to pass them to, and a hint that is read
    // by nothing is worse than one refused by name.
    if (descriptor.compilationHints !== undefined && descriptor.compilationHints.length > 0)
      throw new DOMException("GPUShaderModuleDescriptor.compilationHints is not implemented", "NotSupportedError");
    return new GPUShaderModule(raw.createShaderModule(this._handle, label, descriptor.code.toWellFormed()), label);
  }
  createComputePipeline(descriptor: GPUComputePipelineDescriptor): GPUComputePipeline {
    const layout = pipelineLayout(descriptor.layout);
    const label = (descriptor.label ?? "").toWellFormed();
    const stage = descriptor.compute;
    const names: string[] = [];
    const values: number[] = [];
    const constants = stage.constants;
    if (constants !== undefined) {
      for (const name of Object.keys(constants)) {
        const value = constants[name]!;
        if (!Number.isFinite(value)) throw new TypeError("Pipeline constants must be finite");
        names.push(name);
        values.push(value);
      }
    }
    return new GPUComputePipeline(raw.createComputePipeline(this._handle, label, stage.module._handle,
      (stage.entryPoint ?? "").toWellFormed(), stage.entryPoint !== undefined, names, new Float64Array(values), layout), label);
  }
  createBindGroup(descriptor: GPUBindGroupDescriptor): GPUBindGroup {
    const label = (descriptor.label ?? "").toWellFormed();
    const resources: GPUValue[] = [];
    // Five numbers an entry, because which of the three a resource is
    // travels beside it: the runtime is handed handles and a kind rather
    // than a shape it would have to read three ways.
    const bindings = new Float64Array(descriptor.entries.length * 5);
    let index = 0;
    for (const entry of descriptor.entries) {
      const resource = entry.resource;
      bindings[index++] = size32(entry.binding);
      if (resource instanceof GPUTextureView) {
        resources.push(resource._handle);
        bindings[index++] = 1;
        index += 3;
        continue;
      }
      if (resource instanceof GPUSampler) {
        resources.push(resource._handle);
        bindings[index++] = 2;
        index += 3;
        continue;
      }
      if (resource instanceof GPUExternalTexture) {
        resources.push(resource._handle);
        bindings[index++] = 3;
        index += 3;
        continue;
      }
      resources.push(resource.buffer._handle);
      bindings[index++] = 0;
      bindings[index++] = size64(resource.offset ?? 0);
      bindings[index++] = size64(resource.size ?? 0);
      bindings[index++] = resource.size === undefined ? 0 : 1;
    }
    return new GPUBindGroup(raw.createBindGroup(this._handle, label, descriptor.layout._handle, resources, bindings), label);
  }
  importExternalTexture(descriptor: GPUExternalTextureDescriptor): GPUExternalTexture {
    const label = (descriptor.label ?? "").toWellFormed();
    const colorSpace = descriptor.colorSpace ?? "srgb";
    if (colorSpace !== "srgb" && colorSpace !== "display-p3") {
      throw new TypeError("Invalid PredefinedColorSpace");
    }
    const source = descriptor.source;
    const width = source._externalWidth();
    const height = source._externalHeight();
    if (width <= 0 || height <= 0) {
      throw new DOMException("External texture source has zero size", "OperationError");
    }
    const texture = this.createTexture({
      label,
      size: [width, height],
      format: "rgba8unorm",
      usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST | GPUTextureUsage.RENDER_ATTACHMENT,
    });
    this.queue.copyExternalImageToTexture(
      { source },
      { texture, colorSpace, premultipliedAlpha: true },
      [width, height],
    );
    const view = texture.createView();
    return new GPUExternalTexture(
      raw.createExternalTexture(this._handle, view._handle, label, width, height, colorSpace),
      label,
    );
  }
  pushErrorScope(filter: GPUErrorFilter): void { raw.pushErrorScope(this._handle, filter); }
  async popErrorScope(): Promise<GPUError | null> {
    const error = await raw.popErrorScope(this._handle);
    if (error === null) return null;
    return errorOf(error.kind, error.message);
  }

  // The device's own error surface. `onuncapturederror` is one handler and
  // `addEventListener` is a list, which is what a page has; both go through
  // the single closure the runtime keeps, because Dawn reports to one.
  get onuncapturederror(): ((event: GPUUncapturedErrorEvent) => void) | null {
    return this.errorHandler;
  }
  set onuncapturederror(handler: ((event: GPUUncapturedErrorEvent) => void) | null) {
    this.errorHandler = handler;
    this.listenForErrors();
  }
  addEventListener(type: "uncapturederror", listener: (event: GPUUncapturedErrorEvent) => void): void {
    if (type !== "uncapturederror") return;
    if (!this.errorListeners.includes(listener)) this.errorListeners.push(listener);
    this.listenForErrors();
  }
  removeEventListener(type: "uncapturederror", listener: (event: GPUUncapturedErrorEvent) => void): void {
    if (type !== "uncapturederror") return;
    const at = this.errorListeners.indexOf(listener);
    if (at >= 0) this.errorListeners.splice(at, 1);
    this.listenForErrors();
  }
  dispatchEvent(event: GPUUncapturedErrorEvent): boolean {
    this.deliverError(event);
    return true;
  }
  private deliverError(event: GPUUncapturedErrorEvent): void {
    const handler = this.errorHandler;
    if (handler !== null) handler(event);
    for (const listener of this.errorListeners.slice()) listener(event);
  }
  private listenForErrors(): void {
    if (this.errorHandler === null && this.errorListeners.length === 0) {
      raw.onUncapturedError(this._handle, undefined);
      return;
    }
    raw.onUncapturedError(this._handle, (kind: number, message: string) => {
      this.deliverError(new GPUUncapturedErrorEvent("uncapturederror", { error: errorOf(kind, message) }));
    });
  }
}

export class GPUBuffer extends GPUObject {
  get size(): number { return raw.bufferInfo(this._handle, 0); }
  get usage(): number { return raw.bufferInfo(this._handle, 1); }
  get mapState(): GPUBufferMapState {
    const state = raw.bufferInfo(this._handle, 2);
    return state === 2 ? "mapped" : state === 1 ? "pending" : "unmapped";
  }
  async mapAsync(mode: number, offset: number = 0, size?: number): Promise<void> {
    await raw.mapAsync(this._handle, mode, offset, size ?? 0, size !== undefined);
  }
  getMappedRange(offset: number = 0, size?: number): ArrayBuffer {
    return raw.getMappedRange(this._handle, offset, size ?? 0, size !== undefined);
  }
  unmap(): void { raw.unmap(this._handle); }
  destroy(): void { raw.destroy(this._handle); }
}

export class GPUCommandBuffer extends GPUObject {}
export class GPUSampler extends GPUObject {}
export class GPUTextureView extends GPUObject {}
export class GPUTexture extends GPUObject {
  get width(): number { return raw.textureNumber(this._handle, 0); }
  get height(): number { return raw.textureNumber(this._handle, 1); }
  get depthOrArrayLayers(): number { return raw.textureNumber(this._handle, 2); }
  get mipLevelCount(): number { return raw.textureNumber(this._handle, 3); }
  get sampleCount(): number { return raw.textureNumber(this._handle, 4); }
  get usage(): number { return raw.textureNumber(this._handle, 5); }
  get dimension(): GPUTextureDimension { return raw.textureText(this._handle, 0) as GPUTextureDimension; }
  get format(): GPUTextureFormat { return raw.textureText(this._handle, 1) as GPUTextureFormat; }
  get textureBindingViewDimension(): GPUTextureViewDimension | undefined {
    const value = raw.textureText(this._handle, 2);
    return value === "" ? undefined : value as GPUTextureViewDimension;
  }
  createView(descriptor: GPUTextureViewDescriptor = {}): GPUTextureView {
    const label = (descriptor.label ?? "").toWellFormed();
    return new GPUTextureView(raw.createTextureView(this._handle, {
      arrayLayerCount: size32(descriptor.arrayLayerCount ?? 0), aspect: descriptor.aspect ?? "all",
      baseArrayLayer: size32(descriptor.baseArrayLayer ?? 0), baseMipLevel: size32(descriptor.baseMipLevel ?? 0),
      dimension: optionalEnum(descriptor.dimension), format: optionalEnum(descriptor.format),
      hasArrayLayerCount: descriptor.arrayLayerCount !== undefined, hasMipLevelCount: descriptor.mipLevelCount !== undefined,
      label, mipLevelCount: size32(descriptor.mipLevelCount ?? 0), swizzle: descriptor.swizzle ?? "rgba",
      usage: size32(descriptor.usage ?? 0),
    }), label);
  }
  destroy(): void { raw.destroy(this._handle); }
}
// Generic over what `canvas` answers, so that each kind of context keeps its
// canvas's own type: a window's context answers the window and an offscreen
// canvas's answers the canvas, each the same object the program holds.
export class GPUCanvasContext<C = GPUCanvasTarget> {
  private settings: GPUCanvasConfiguration | null = null;
  private texture: GPUTexture | null = null;
  private generation: number = -1;
  // An offscreen canvas has no swapchain: the context makes a texture of the
  // canvas's size and hands out that one until the canvas takes it away.
  private readonly offscreen: GPUOffscreenCanvasTarget | null;
  private textureWidth = 0;
  private textureHeight = 0;

  constructor(readonly _handle: GPUValue | null, readonly canvas: C,
      offscreen: GPUOffscreenCanvasTarget | null = null) {
    this.offscreen = offscreen;
  }

  configure(configuration: GPUCanvasConfiguration): void {
    const handle = this._handle;
    if (handle === null) {
      this.configureOffscreen(configuration);
      return;
    }
    const formats: GPUTextureFormat[] = [];
    const viewFormats: string[] = [];
    for (const format of configuration.viewFormats ?? []) { formats.push(format); viewFormats.push(format); }
    const usage = size32(configuration.usage ?? GPUTextureUsage.RENDER_ATTACHMENT);
    const colorSpace = configuration.colorSpace ?? "srgb";
    const toneMappingMode = configuration.toneMapping?.mode ?? "standard";
    const alphaMode = configuration.alphaMode ?? "opaque";
    const presentMode = configuration.presentMode ?? "fifo";
    raw.configureCanvas(handle, { device: configuration.device._handle,
      format: configuration.format, usage, viewFormats, colorSpace, toneMappingMode, alphaMode, presentMode });
    this.settings = { device: configuration.device, format: configuration.format, usage,
      viewFormats: formats, colorSpace, toneMapping: { mode: toneMappingMode }, alphaMode, presentMode };
    this.forget();
  }

  unconfigure(): void {
    const handle = this._handle;
    if (handle !== null) raw.unconfigureCanvas(handle);
    this.settings = null;
    this.forget();
  }

  /// The standard's checks for a canvas with no swapchain: the formats a
  /// canvas takes, and the colour spaces this build draws in.
  private configureOffscreen(configuration: GPUCanvasConfiguration): void {
    const format = configuration.format;
    if (format !== "bgra8unorm" && format !== "rgba8unorm" && format !== "rgba16float") {
      throw new TypeError(format + " is not a canvas format");
    }
    const colorSpace = configuration.colorSpace ?? "srgb";
    if (colorSpace !== "srgb" && colorSpace !== "display-p3") {
      throw new TypeError("Invalid PredefinedColorSpace");
    }
    const toneMappingMode = configuration.toneMapping?.mode ?? "standard";
    if (toneMappingMode !== "standard" && toneMappingMode !== "extended") {
      throw new TypeError("Invalid GPUCanvasToneMappingMode");
    }
    const formats: GPUTextureFormat[] = [];
    for (const view of configuration.viewFormats ?? []) formats.push(view);
    const usage = size32(configuration.usage ?? GPUTextureUsage.RENDER_ATTACHMENT);
    this.settings = { device: configuration.device, format, usage, viewFormats: formats,
      colorSpace, toneMapping: { mode: toneMappingMode },
      alphaMode: configuration.alphaMode ?? "opaque" };
    this.forget();
  }

  /// The texture an offscreen canvas holds now, or null where nothing has
  /// asked for one since the canvas last took it: what `drawImage` and
  /// `transferToImageBitmap` read.
  _offscreenTexture(): GPUTexture | null { return this.texture; }

  /// Whether what the texture holds is opaque, which the standard says of
  /// `alphaMode: "opaque"` whatever the alpha channel was written as.
  _opaque(): boolean { return (this.settings?.alphaMode ?? "opaque") === "opaque"; }

  /// Whether the offscreen canvas was configured in Display P3.
  _displayP3(): boolean { return this.settings?.colorSpace === "display-p3"; }

  /// The canvas took the texture: the next `getCurrentTexture` makes another.
  _expire(): void { this.forget(); }

  getConfiguration(): GPUCanvasConfiguration | null { return this.settings; }

  // The runtime presents the acquired texture at the end of the frame and
  // counts that up, so a second call inside one frame is the same texture and
  // the first call after a present is a new one.
  getCurrentTexture(): GPUTexture {
    const handle = this._handle;
    const offscreen = this.offscreen;
    if (handle === null || offscreen !== null) return this.offscreenTexture();
    const texture = this.texture;
    if (texture !== null && raw.canvasGeneration(handle) === this.generation) return texture;
    const acquired = new GPUTexture(raw.canvasTexture(handle), "");
    this.texture = acquired;
    // After the acquisition rather than before it: acquiring resizes, and a
    // resize expires the frame it was asked in.
    this.generation = raw.canvasGeneration(handle);
    return acquired;
  }

  /// The canvas's texture, made to its size. The context adds the usages it
  /// needs to be drawn by a 2D context and read back to the ones the program
  /// configured.
  private offscreenTexture(): GPUTexture {
    const settings = this.settings;
    const offscreen = this.offscreen;
    if (settings === null || offscreen === null) {
      throw new Error("InvalidStateError: the canvas context is not configured");
    }
    const width = Math.max(1, offscreen.width), height = Math.max(1, offscreen.height);
    const current = this.texture;
    if (current !== null && this.textureWidth === width && this.textureHeight === height) return current;
    const made = settings.device.createTexture({
      size: [width, height], format: settings.format, viewFormats: settings.viewFormats,
      usage: (settings.usage ?? 0) | GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC
        | GPUTextureUsage.TEXTURE_BINDING,
    });
    this.texture = made;
    this.textureWidth = width;
    this.textureHeight = height;
    return made;
  }

  private forget(): void {
    this.texture = null;
    this.generation = -1;
  }
}

export class GPUExternalTexture extends GPUObject {}
export class GPUShaderModule extends GPUObject {
  async getCompilationInfo(): Promise<GPUCompilationInfo> {
    const raws = await raw.shaderInfo(this._handle);
    const messages: GPUCompilationMessage[] = [];
    for (const message of raws)
      messages.push(new GPUCompilationMessage(message.message, message.type as GPUCompilationMessageType,
        message.lineNum, message.linePos, message.offset, message.length));
    return new GPUCompilationInfo(messages);
  }
}
export class GPUBindGroupLayout extends GPUObject {}
export class GPUBindGroup extends GPUObject {}
export class GPUPipelineLayout extends GPUObject {}
export class GPURenderBundle extends GPUObject {}
export class GPUQuerySet extends GPUObject {
  get type(): GPUQueryType { return raw.queryType(this._handle) as GPUQueryType; }
  get count(): number { return raw.queryCount(this._handle); }
  destroy(): void { raw.destroy(this._handle); }
}
class GPUPipeline extends GPUObject {
  getBindGroupLayout(index: number): GPUBindGroupLayout {
    return new GPUBindGroupLayout(raw.getBindGroupLayout(this._handle, index), "");
  }
}
export class GPUComputePipeline extends GPUPipeline {}
export class GPURenderPipeline extends GPUPipeline {}

export class GPUComputePassEncoder extends GPUBindingCommands {
  override setBindGroup(index: number, bindGroup: GPUBindGroup | null, dynamicOffsets?: number[]): void;
  override setBindGroup(index: number, bindGroup: GPUBindGroup | null, dynamicOffsetsData: Uint32Array,
    dynamicOffsetsDataStart: number, dynamicOffsetsDataLength: number): void;
  override setBindGroup(index: number, bindGroup: GPUBindGroup | null, dynamicOffsets?: number[] | Uint32Array,
    start: number = 0, length?: number): void {
    const handle = bindGroup === null ? null : bindGroup._handle;
    if (dynamicOffsets === undefined) {
      raw.setComputeBindGroup(this._handle, index, handle, NO_DYNAMIC_OFFSETS, 0, 0, false);
      return;
    }
    this._computeWithOffsets(index, handle, dynamicOffsets, start, length);
  }
  private _computeWithOffsets(index: number, handle: GPUValue | null, dynamicOffsets: number[] | Uint32Array,
    start: number, length?: number): void {
    if (dynamicOffsets instanceof Uint32Array) {
      raw.setComputeBindGroup(this._handle, index, handle, dynamicOffsets, start,
        length ?? dynamicOffsets.length, true);
      return;
    }
    raw.setBindGroupNumbers(this._handle, index, handle, dynamicOffsets, start,
      length ?? dynamicOffsets.length);
  }
  setPipeline(pipeline: GPUComputePipeline): void { raw.setComputePipeline(this._handle, pipeline._handle); }
  dispatchWorkgroups(x: number, y: number = 1, z: number = 1): void {
    raw.dispatchWorkgroups(this._handle, x, y, z);
  }
  dispatchWorkgroupsIndirect(indirectBuffer: GPUBuffer, indirectOffset: number): void {
    raw.dispatchWorkgroupsIndirect(this._handle, indirectBuffer._handle, indirectOffset);
  }
  end(): void { raw.endComputePass(this._handle); }
}

export class GPURenderBundleEncoder extends GPURenderCommands {
  finish(descriptor: GPURenderBundleDescriptor = {}): GPURenderBundle {
    const label = (descriptor.label ?? "").toWellFormed();
    return new GPURenderBundle(raw.finishBundle(this._handle, label), label);
  }
}

export class GPURenderPassEncoder extends GPURenderCommands {
  setViewport(x: number, y: number, width: number, height: number, minDepth: number, maxDepth: number): void {
    raw.setViewport(this._handle, finiteFloat(x), finiteFloat(y), finiteFloat(width), finiteFloat(height), finiteFloat(minDepth), finiteFloat(maxDepth));
  }
  setScissorRect(x: number, y: number, width: number, height: number): void { raw.setScissorRect(this._handle, x, y, width, height); }
  setBlendConstant(color: GPUColor): void { raw.setBlendConstant(this._handle, colorValue(color)); }
  setStencilReference(reference: number): void { raw.setStencilReference(this._handle, reference); }
  beginOcclusionQuery(index: number): void { raw.beginOcclusionQuery(this._handle, index); }
  endOcclusionQuery(): void { raw.endOcclusionQuery(this._handle); }
  executeBundles(bundles: GPURenderBundle[]): void {
    const handles: GPUValue[] = [];
    for (const bundle of bundles) handles.push(bundle._handle);
    raw.executeBundles(this._handle, handles);
  }
  end(): void { raw.endRenderPass(this._handle); }
}

export class GPUCommandEncoder extends GPUCommands {
  beginRenderPass(descriptor: GPURenderPassDescriptor): GPURenderPassEncoder {
    const normalized = renderPass(descriptor);
    return new GPURenderPassEncoder(raw.beginRenderPass(this._handle, normalized), normalized.label);
  }
  clearBuffer(buffer: GPUBuffer, offset: number = 0, size?: number): void {
    raw.clearBuffer(this._handle, buffer._handle, offset, size ?? 0, size !== undefined);
  }
  resolveQuerySet(querySet: GPUQuerySet, firstQuery: number, queryCount: number, destination: GPUBuffer, destinationOffset: number): void {
    raw.resolveQuerySet(this._handle, querySet._handle, firstQuery, queryCount, destination._handle, destinationOffset);
  }
  copyBufferToTexture(source: GPUTexelCopyBufferInfo, destination: GPUTexelCopyTextureInfo, copySize: GPUExtent3D): void {
    raw.copyBufferTexture(this._handle, bufferCopy(source, source.buffer), textureCopy(destination), extent3D(copySize), true);
  }
  copyTextureToBuffer(source: GPUTexelCopyTextureInfo, destination: GPUTexelCopyBufferInfo, copySize: GPUExtent3D): void {
    raw.copyBufferTexture(this._handle, bufferCopy(destination, destination.buffer), textureCopy(source), extent3D(copySize), false);
  }
  copyTextureToTexture(source: GPUTexelCopyTextureInfo, destination: GPUTexelCopyTextureInfo, copySize: GPUExtent3D): void {
    raw.copyTexture(this._handle, textureCopy(source), textureCopy(destination), extent3D(copySize));
  }
  beginComputePass(descriptor: GPUComputePassDescriptor = {}): GPUComputePassEncoder {
    const label = (descriptor.label ?? "").toWellFormed();
    return new GPUComputePassEncoder(raw.beginComputePass(this._handle, label, timestampWrites(descriptor.timestampWrites)), label);
  }
  copyBufferToBuffer(source: GPUBuffer, destination: GPUBuffer, size?: number): void;
  copyBufferToBuffer(source: GPUBuffer, sourceOffset: number, destination: GPUBuffer,
    destinationOffset: number, size?: number): void;
  // Two shapes, which is what the standard has: the short one copies from the
  // start of each buffer, and a size nobody wrote is the rest of the source.
  copyBufferToBuffer(source: GPUBuffer, second: GPUBuffer | number, third?: GPUBuffer | number,
    fourth?: number, fifth?: number): void {
    let sourceOffset = 0, destinationOffset = 0, size: number | undefined;
    let destination: GPUBuffer;
    if (second instanceof GPUBuffer) {
      destination = second;
      size = typeof third === "number" ? third : undefined;
    } else {
      if (!(third instanceof GPUBuffer)) throw new TypeError("copyBufferToBuffer wants a destination buffer");
      sourceOffset = size64(second);
      destination = third;
      destinationOffset = size64(fourth ?? 0);
      size = fifth;
    }
    raw.copyBufferToBuffer(this._handle, source._handle, sourceOffset,
      destination._handle, destinationOffset, size64(size ?? source.size - sourceOffset));
  }
  finish(descriptor: GPUCommandBufferDescriptor = {}): GPUCommandBuffer {
    const label = (descriptor.label ?? "").toWellFormed();
    return new GPUCommandBuffer(raw.finish(this._handle, label), label);
  }
}

export class GPUQueue extends GPUObject {
  writeTexture(destination: GPUTexelCopyTextureInfo, data: GPUAllowSharedBufferSource,
    dataLayout: GPUTexelCopyBufferLayout, size: GPUExtent3D): void {
    const target = textureCopy(destination);
    let storage: ArrayBuffer | SharedArrayBuffer;
    let offset = 0;
    let length = 0;
    if (data instanceof ArrayBuffer || data instanceof SharedArrayBuffer) {
      storage = data; length = data.byteLength;
    } else {
      if (!ArrayBuffer.isView(data)) throw new TypeError("Expected a BufferSource");
      storage = data.buffer; offset = data.byteOffset; length = data.byteLength;
    }
    if (storage instanceof ArrayBuffer && storage.detached) throw new TypeError("Cannot write a detached ArrayBuffer");
    const layout = bufferCopy(dataLayout);
    const extent = extent3D(size);
    if (storage instanceof SharedArrayBuffer) raw.writeSharedTexture(this._handle, target, storage, offset, length, layout, extent);
    else raw.writeTexture(this._handle, target, storage, offset, length, layout, extent);
  }
  submit(commandBuffers: GPUCommandBuffer[]): void {
    const handles: GPUValue[] = [];
    for (const command of commandBuffers) handles.push(command._handle);
    raw.submit(this._handle, handles);
  }
  onSubmittedWorkDone(): Promise<void> { return raw.onSubmittedWorkDone(this._handle); }

  /// An image's pixels into a texture, which is where the 2D context and
  /// WebGPU meet. The checks the standard makes of the source throw; the
  /// ones it makes of the destination are validation errors on the device,
  /// reported the way every other one is.
  copyExternalImageToTexture(source: GPUCopyExternalImageSourceInfo,
      destination: GPUCopyExternalImageDestInfo, copySize: GPUExtent3D): void {
    let sourceX = 0, sourceY = 0;
    const origin = source.origin;
    if (origin !== undefined) {
      if (Array.isArray(origin)) {
        if (origin.length > 2) throw new TypeError("GPUOrigin2D needs at most two coordinates");
        sourceX = size32(origin[0] ?? 0); sourceY = size32(origin[1] ?? 0);
      } else { sourceX = size32(origin.x ?? 0); sourceY = size32(origin.y ?? 0); }
    }
    const size = extent3D(copySize);
    const image = source.source;
    if (sourceX + size.width > image._externalWidth() || sourceY + size.height > image._externalHeight()
        || size.depthOrArrayLayers > 1) {
      throw new Error("OperationError: the copy reaches outside the source image");
    }
    const target = textureCopy(destination);
    const texture = destination.texture;
    const refuse = (why: string): void => {
      raw.injectValidationError(texture._handle, "copyExternalImageToTexture: " + why);
    };
    const usage = texture.usage;
    if ((usage & GPUTextureUsage.RENDER_ATTACHMENT) === 0 || (usage & GPUTextureUsage.COPY_DST) === 0) {
      return refuse("the destination needs RENDER_ATTACHMENT and COPY_DST usage");
    }
    if (texture.dimension !== "2d") return refuse("the destination is not a 2d texture");
    if (texture.sampleCount !== 1) return refuse("the destination is multisampled");
    if (target.aspect !== "all") return refuse("the destination aspect is not \"all\"");
    if (!EXTERNAL_COPY_FORMATS.includes(texture.format)) {
      return refuse(texture.format + " is not a format an external image is copied into");
    }
    const level = target.mipLevel;
    if (level >= texture.mipLevelCount) return refuse("no such mip level");
    const levelWidth = Math.max(1, texture.width >> level);
    const levelHeight = Math.max(1, texture.height >> level);
    if (target.originX + size.width > levelWidth || target.originY + size.height > levelHeight
        || target.originZ + size.depthOrArrayLayers > texture.depthOrArrayLayers) {
      return refuse("the copy reaches outside the destination");
    }
    if (size.width === 0 || size.height === 0 || size.depthOrArrayLayers === 0) return;
    image._copyExternalImage(this, {
      texture, sourceX, sourceY, width: size.width, height: size.height,
      x: target.originX, y: target.originY, z: target.originZ, mipLevel: level,
      flipY: source.flipY ?? false, premultipliedAlpha: destination.premultipliedAlpha ?? false,
      displayP3: destination.colorSpace === "display-p3",
    });
  }
  writeBuffer(buffer: GPUBuffer, bufferOffset: number, data: GPUAllowSharedBufferSource,
    dataOffset: number = 0, size?: number): void {
    const destination = size64(bufferOffset);
    let storage: ArrayBuffer | SharedArrayBuffer;
    let byteOffset = 0;
    let byteLength = 0;
    let elementSize = 1;
    if (data instanceof ArrayBuffer || data instanceof SharedArrayBuffer) {
      storage = data;
      byteLength = data.byteLength;
    } else {
      if (!ArrayBuffer.isView(data)) throw new TypeError("Expected a BufferSource");
      storage = data.buffer;
      byteOffset = data.byteOffset;
      byteLength = data.byteLength;
      if (data instanceof Int16Array || data instanceof Uint16Array || data instanceof Float16Array)
        elementSize = 2;
      else if (data instanceof Int32Array || data instanceof Uint32Array || data instanceof Float32Array)
        elementSize = 4;
      else if (data instanceof Float64Array || data instanceof BigInt64Array || data instanceof BigUint64Array)
        elementSize = 8;
    }
    if (storage instanceof ArrayBuffer && storage.detached)
      throw new TypeError("Cannot write a detached ArrayBuffer");
    const offset = size64(dataOffset) * elementSize;
    const bytes = size === undefined ? byteLength - offset : size64(size) * elementSize;
    if (offset > byteLength || bytes > byteLength - offset || bytes % 4 !== 0)
      throw new DOMException("Invalid source range for GPUQueue.writeBuffer", "OperationError");
    if (storage instanceof SharedArrayBuffer)
      raw.writeSharedBuffer(this._handle, buffer._handle, destination, storage, byteOffset + offset, bytes);
    else raw.writeBuffer(this._handle, buffer._handle, destination, storage, byteOffset + offset, bytes);
  }
}

export const gpu = new GPU();
