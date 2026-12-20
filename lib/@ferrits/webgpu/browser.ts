// The half of WebGPU whose sources are a page's: a video frame, a canvas, an
// image bitmap. Their handles are `JsValue`s, which a native build refuses to
// name at all, so these two live behind their own specifier rather than on
// `GPUDevice` and `GPUQueue`: importing `ferrits:webgpu` into a native program
// must not drag a document in.
//
//     import { importExternalTexture } from "ferrits:webgpu/browser";

import * as raw from "ferrits:webgpu/raw";
import { GPUExternalTexture, type GPUDevice, type GPUQueue, type GPUExtent3D,
  type GPUObjectDescriptorBase, type GPUImageSource, type GPUOrigin2D,
  type GPUCopyExternalImageDestInfo } from "./index";

/// The page's half of `GPUExternalTextureDescriptor`: its source is a page's
/// video or frame by `JsValue` handle.
export interface GPUExternalPageTextureDescriptor extends GPUObjectDescriptorBase {
  source: GPUImageSource;
  colorSpace?: "srgb" | "display-p3";
}

/// The page's half of `GPUCopyExternalImageSourceInfo`: its source is a
/// page's image, video or canvas, by handle.
export interface GPUCopyExternalPageImageSourceInfo {
  source: GPUImageSource;
  origin?: GPUOrigin2D;
  flipY?: boolean;
}

function size32(value: number): number {
  const result = Math.trunc(value);
  if (!Number.isFinite(result) || result < 0 || result > 4294967295)
    throw new TypeError("WebGPU integer is outside the unsigned 32-bit range");
  return result;
}

export function importExternalTexture(device: GPUDevice,
    descriptor: GPUExternalPageTextureDescriptor): GPUExternalTexture {
  const label = (descriptor.label ?? "").toWellFormed();
  const source = descriptor.source.raw as JsValue;
  return new GPUExternalTexture(raw.importExternalTexture(device._handle, source,
    label, descriptor.colorSpace ?? "srgb"), label);
}

export function copyExternalImageToTexture(queue: GPUQueue,
    source: GPUCopyExternalPageImageSourceInfo, destination: GPUCopyExternalImageDestInfo,
    copySize: GPUExtent3D): void {
  let x = 0, y = 0;
  const origin = source.origin;
  if (origin !== undefined) {
    if (Array.isArray(origin)) {
      if (origin.length > 2) throw new TypeError("GPUOrigin2D needs at most two coordinates");
      x = size32(origin[0] ?? 0); y = size32(origin[1] ?? 0);
    } else { x = size32(origin.x ?? 0); y = size32(origin.y ?? 0); }
  }
  const image = source.source.raw as JsValue;
  const size = Array.isArray(copySize)
    ? { width: size32(copySize[0] ?? 1), height: size32(copySize[1] ?? 1),
        depthOrArrayLayers: size32(copySize[2] ?? 1) }
    : { width: size32(copySize.width), height: size32(copySize.height ?? 1),
        depthOrArrayLayers: size32(copySize.depthOrArrayLayers ?? 1) };
  raw.copyExternalImage(queue._handle, image, {
    originX: x, originY: y, flipY: source.flipY ?? false,
    colorSpace: destination.colorSpace ?? "srgb",
    premultipliedAlpha: destination.premultipliedAlpha ?? false,
  }, {
    aspect: destination.aspect ?? "all",
    mipLevel: size32(destination.mipLevel ?? 0),
    originX: 0, originY: 0, originZ: 0,
    texture: destination.texture._handle,
  }, size);
}
