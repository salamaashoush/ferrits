// `ferrits:raylib/textures`, one wrapper per raylib entry point in it.
//
// Written by `runtime/vendor/raylib/genshim.py` from `raylib.h`, which is
// the only place to change any of it: the same parse writes the member
// table, the runtime table and the TypeScript over them, so the four cannot
// disagree about arity. `runtime/gfx.c` beside this is the hand-written
// half, and `runtime/gfx.h` carries what they share.
//
// The marshalling is described at the top of the generator. In short: a
// value struct arrives flattened or through a `Float64Array` window and
// leaves through one, a `Color` is one `i64` as 0xRRGGBBAA, and anything
// holding a pointer of its own is malloc'd once and travels as an `i64`.
#include "gfx.h"

int64_t ts_gfx_load_image(const char *fileName) {
    Image r = LoadImage(fileName);
    if (r.data == NULL) tsi_gfx_fail("LoadImage");
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_load_image_raw(const char *fileName, int64_t width, int64_t height, int64_t format, int64_t headerSize) {
    Image r = LoadImageRaw(fileName, (int)(width), (int)(height), (int)(format), (int)(headerSize));
    if (r.data == NULL) tsi_gfx_fail("LoadImageRaw");
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_load_image_anim(const char *fileName, int32_t *frames, size_t frames_len) {
    (void)frames_len;
    Image r = LoadImageAnim(fileName, (int *)(void *)frames);
    if (r.data == NULL) tsi_gfx_fail("LoadImageAnim");
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_load_image_anim_from_memory(const char *fileType, uint8_t *fileData, size_t fileData_len, int64_t dataSize, int32_t *frames, size_t frames_len) {
    (void)fileData_len;
    (void)frames_len;
    Image r = LoadImageAnimFromMemory(fileType, (unsigned char *)(void *)fileData, (int)(dataSize), (int *)(void *)frames);
    if (r.data == NULL) tsi_gfx_fail("LoadImageAnimFromMemory");
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_load_image_from_memory(const char *fileType, uint8_t *fileData, size_t fileData_len, int64_t dataSize) {
    (void)fileData_len;
    Image r = LoadImageFromMemory(fileType, (unsigned char *)(void *)fileData, (int)(dataSize));
    if (r.data == NULL) tsi_gfx_fail("LoadImageFromMemory");
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_load_image_from_texture(int64_t texture_id, int64_t texture_width, int64_t texture_height, int64_t texture_mipmaps, int64_t texture_format) {
    Texture texture_v;
    texture_v.id = (unsigned int)texture_id;
    texture_v.width = (int)texture_width;
    texture_v.height = (int)texture_height;
    texture_v.mipmaps = (int)texture_mipmaps;
    texture_v.format = (int)texture_format;
    Image r = LoadImageFromTexture(texture_v);
    if (r.data == NULL) tsi_gfx_fail("LoadImageFromTexture");
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_load_image_from_screen(void) {
    Image r = LoadImageFromScreen();
    if (r.data == NULL) tsi_gfx_fail("LoadImageFromScreen");
    return tsi_gfx_box(&r, sizeof r);
}

bool ts_gfx_is_image_valid(int64_t image) {
    return IsImageValid(*(Image *)(intptr_t)image);
}

void ts_gfx_unload_image(int64_t image) {
    UnloadImage(*(Image *)(intptr_t)image);
    tsi_gfx_unbox(image);
}

bool ts_gfx_export_image(int64_t image, const char *fileName) {
    return ExportImage(*(Image *)(intptr_t)image, fileName);
}

bool ts_gfx_export_image_as_code(int64_t image, const char *fileName) {
    return ExportImageAsCode(*(Image *)(intptr_t)image, fileName);
}

int64_t ts_gfx_gen_image_color(int64_t width, int64_t height, int64_t color) {
    Image r = GenImageColor((int)(width), (int)(height), tsi_gfx_color(color));
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_gen_image_gradient_linear(int64_t width, int64_t height, int64_t direction, int64_t start, int64_t end) {
    Image r = GenImageGradientLinear((int)(width), (int)(height), (int)(direction), tsi_gfx_color(start), tsi_gfx_color(end));
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_gen_image_gradient_radial(int64_t width, int64_t height, double density, int64_t inner, int64_t outer) {
    Image r = GenImageGradientRadial((int)(width), (int)(height), (float)density, tsi_gfx_color(inner), tsi_gfx_color(outer));
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_gen_image_gradient_square(int64_t width, int64_t height, double density, int64_t inner, int64_t outer) {
    Image r = GenImageGradientSquare((int)(width), (int)(height), (float)density, tsi_gfx_color(inner), tsi_gfx_color(outer));
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_gen_image_checked(int64_t width, int64_t height, int64_t checksX, int64_t checksY, int64_t col1, int64_t col2) {
    Image r = GenImageChecked((int)(width), (int)(height), (int)(checksX), (int)(checksY), tsi_gfx_color(col1), tsi_gfx_color(col2));
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_gen_image_white_noise(int64_t width, int64_t height, double factor) {
    Image r = GenImageWhiteNoise((int)(width), (int)(height), (float)factor);
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_gen_image_perlin_noise(int64_t width, int64_t height, int64_t offsetX, int64_t offsetY, double scale) {
    Image r = GenImagePerlinNoise((int)(width), (int)(height), (int)(offsetX), (int)(offsetY), (float)scale);
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_gen_image_cellular(int64_t width, int64_t height, int64_t tileSize) {
    Image r = GenImageCellular((int)(width), (int)(height), (int)(tileSize));
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_gen_image_text(int64_t width, int64_t height, const char *text) {
    Image r = GenImageText((int)(width), (int)(height), text);
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_image_copy(int64_t image) {
    Image r = ImageCopy(*(Image *)(intptr_t)image);
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_image_from_image(int64_t image, double rec_x, double rec_y, double rec_width, double rec_height) {
    Rectangle rec_v;
    rec_v.x = (float)rec_x;
    rec_v.y = (float)rec_y;
    rec_v.width = (float)rec_width;
    rec_v.height = (float)rec_height;
    Image r = ImageFromImage(*(Image *)(intptr_t)image, rec_v);
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_image_from_channel(int64_t image, int64_t selectedChannel) {
    Image r = ImageFromChannel(*(Image *)(intptr_t)image, (int)(selectedChannel));
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_image_text(const char *text, int64_t fontSize, int64_t color) {
    Image r = ImageText(text, (int)(fontSize), tsi_gfx_color(color));
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_image_text_ex(int64_t font, const char *text, double fontSize, double spacing, int64_t tint) {
    Image r = ImageTextEx(*(Font *)(intptr_t)font, text, (float)fontSize, (float)spacing, tsi_gfx_color(tint));
    return tsi_gfx_box(&r, sizeof r);
}

void ts_gfx_image_format(int64_t image, int64_t newFormat) {
    ImageFormat((Image *)(intptr_t)image, (int)(newFormat));
}

void ts_gfx_image_to_pot(int64_t image, int64_t fill) {
    ImageToPOT((Image *)(intptr_t)image, tsi_gfx_color(fill));
}

void ts_gfx_image_crop(int64_t image, double crop_x, double crop_y, double crop_width, double crop_height) {
    Rectangle crop_v;
    crop_v.x = (float)crop_x;
    crop_v.y = (float)crop_y;
    crop_v.width = (float)crop_width;
    crop_v.height = (float)crop_height;
    ImageCrop((Image *)(intptr_t)image, crop_v);
}

void ts_gfx_image_alpha_crop(int64_t image, double threshold) {
    ImageAlphaCrop((Image *)(intptr_t)image, (float)threshold);
}

void ts_gfx_image_alpha_clear(int64_t image, int64_t color, double threshold) {
    ImageAlphaClear((Image *)(intptr_t)image, tsi_gfx_color(color), (float)threshold);
}

void ts_gfx_image_alpha_mask(int64_t image, int64_t alphaMask) {
    ImageAlphaMask((Image *)(intptr_t)image, *(Image *)(intptr_t)alphaMask);
}

void ts_gfx_image_alpha_premultiply(int64_t image) {
    ImageAlphaPremultiply((Image *)(intptr_t)image);
}

void ts_gfx_image_blur_gaussian(int64_t image, int64_t blurSize) {
    ImageBlurGaussian((Image *)(intptr_t)image, (int)(blurSize));
}

void ts_gfx_image_kernel_convolution(int64_t image, float *kernel, size_t kernel_len, int64_t kernelSize) {
    (void)kernel_len;
    ImageKernelConvolution((Image *)(intptr_t)image, (float *)(void *)kernel, (int)(kernelSize));
}

void ts_gfx_image_resize(int64_t image, int64_t newWidth, int64_t newHeight) {
    ImageResize((Image *)(intptr_t)image, (int)(newWidth), (int)(newHeight));
}

void ts_gfx_image_resize_nn(int64_t image, int64_t newWidth, int64_t newHeight) {
    ImageResizeNN((Image *)(intptr_t)image, (int)(newWidth), (int)(newHeight));
}

void ts_gfx_image_resize_canvas(int64_t image, int64_t newWidth, int64_t newHeight, int64_t offsetX, int64_t offsetY, int64_t fill) {
    ImageResizeCanvas((Image *)(intptr_t)image, (int)(newWidth), (int)(newHeight), (int)(offsetX), (int)(offsetY), tsi_gfx_color(fill));
}

void ts_gfx_image_mipmaps(int64_t image) {
    ImageMipmaps((Image *)(intptr_t)image);
}

void ts_gfx_image_dither(int64_t image, int64_t rBpp, int64_t gBpp, int64_t bBpp, int64_t aBpp) {
    ImageDither((Image *)(intptr_t)image, (int)(rBpp), (int)(gBpp), (int)(bBpp), (int)(aBpp));
}

void ts_gfx_image_flip_vertical(int64_t image) {
    ImageFlipVertical((Image *)(intptr_t)image);
}

void ts_gfx_image_flip_horizontal(int64_t image) {
    ImageFlipHorizontal((Image *)(intptr_t)image);
}

void ts_gfx_image_rotate(int64_t image, int64_t degrees) {
    ImageRotate((Image *)(intptr_t)image, (int)(degrees));
}

void ts_gfx_image_rotate_cw(int64_t image) {
    ImageRotateCW((Image *)(intptr_t)image);
}

void ts_gfx_image_rotate_ccw(int64_t image) {
    ImageRotateCCW((Image *)(intptr_t)image);
}

void ts_gfx_image_color_tint(int64_t image, int64_t color) {
    ImageColorTint((Image *)(intptr_t)image, tsi_gfx_color(color));
}

void ts_gfx_image_color_invert(int64_t image) {
    ImageColorInvert((Image *)(intptr_t)image);
}

void ts_gfx_image_color_grayscale(int64_t image) {
    ImageColorGrayscale((Image *)(intptr_t)image);
}

void ts_gfx_image_color_contrast(int64_t image, int64_t contrast) {
    ImageColorContrast((Image *)(intptr_t)image, (int)(contrast));
}

void ts_gfx_image_color_brightness(int64_t image, int64_t brightness) {
    ImageColorBrightness((Image *)(intptr_t)image, (int)(brightness));
}

void ts_gfx_image_color_replace(int64_t image, int64_t color, int64_t replace) {
    ImageColorReplace((Image *)(intptr_t)image, tsi_gfx_color(color), tsi_gfx_color(replace));
}

void ts_gfx_get_image_alpha_border(int64_t image, double threshold, double *out, size_t out_len) {
    Rectangle r = GetImageAlphaBorder(*(Image *)(intptr_t)image, (float)threshold);
    tsi_gfx_write_rectangle(out, out_len, r);
}

int64_t ts_gfx_get_image_color(int64_t image, int64_t x, int64_t y) {
    return tsi_gfx_color_out(GetImageColor(*(Image *)(intptr_t)image, (int)(x), (int)(y)));
}

void ts_gfx_image_clear_background(int64_t dst, int64_t color) {
    ImageClearBackground((Image *)(intptr_t)dst, tsi_gfx_color(color));
}

void ts_gfx_image_draw_pixel(int64_t dst, int64_t posX, int64_t posY, int64_t color) {
    ImageDrawPixel((Image *)(intptr_t)dst, (int)(posX), (int)(posY), tsi_gfx_color(color));
}

void ts_gfx_image_draw_pixel_v(int64_t dst, double position_x, double position_y, int64_t color) {
    Vector2 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    ImageDrawPixelV((Image *)(intptr_t)dst, position_v, tsi_gfx_color(color));
}

void ts_gfx_image_draw_line(int64_t dst, int64_t startPosX, int64_t startPosY, int64_t endPosX, int64_t endPosY, int64_t color) {
    ImageDrawLine((Image *)(intptr_t)dst, (int)(startPosX), (int)(startPosY), (int)(endPosX), (int)(endPosY), tsi_gfx_color(color));
}

void ts_gfx_image_draw_line_v(int64_t dst, double start_x, double start_y, double end_x, double end_y, int64_t color) {
    Vector2 start_v;
    start_v.x = (float)start_x;
    start_v.y = (float)start_y;
    Vector2 end_v;
    end_v.x = (float)end_x;
    end_v.y = (float)end_y;
    ImageDrawLineV((Image *)(intptr_t)dst, start_v, end_v, tsi_gfx_color(color));
}

void ts_gfx_image_draw_line_ex(int64_t dst, double start_x, double start_y, double end_x, double end_y, int64_t thick, int64_t color) {
    Vector2 start_v;
    start_v.x = (float)start_x;
    start_v.y = (float)start_y;
    Vector2 end_v;
    end_v.x = (float)end_x;
    end_v.y = (float)end_y;
    ImageDrawLineEx((Image *)(intptr_t)dst, start_v, end_v, (int)(thick), tsi_gfx_color(color));
}

void ts_gfx_image_draw_line_strip(int64_t dst, float *points, size_t points_len, int64_t pointCount, int64_t color) {
    (void)points_len;
    ImageDrawLineStrip((Image *)(intptr_t)dst, (Vector2 *)(void *)points, (int)(pointCount), tsi_gfx_color(color));
}

void ts_gfx_image_draw_triangle(int64_t dst, double v1_x, double v1_y, double v2_x, double v2_y, double v3_x, double v3_y, int64_t color) {
    Vector2 v1_v;
    v1_v.x = (float)v1_x;
    v1_v.y = (float)v1_y;
    Vector2 v2_v;
    v2_v.x = (float)v2_x;
    v2_v.y = (float)v2_y;
    Vector2 v3_v;
    v3_v.x = (float)v3_x;
    v3_v.y = (float)v3_y;
    ImageDrawTriangle((Image *)(intptr_t)dst, v1_v, v2_v, v3_v, tsi_gfx_color(color));
}

void ts_gfx_image_draw_triangle_gradient(int64_t dst, double v1_x, double v1_y, double v2_x, double v2_y, double v3_x, double v3_y, int64_t c1, int64_t c2, int64_t c3) {
    Vector2 v1_v;
    v1_v.x = (float)v1_x;
    v1_v.y = (float)v1_y;
    Vector2 v2_v;
    v2_v.x = (float)v2_x;
    v2_v.y = (float)v2_y;
    Vector2 v3_v;
    v3_v.x = (float)v3_x;
    v3_v.y = (float)v3_y;
    ImageDrawTriangleGradient((Image *)(intptr_t)dst, v1_v, v2_v, v3_v, tsi_gfx_color(c1), tsi_gfx_color(c2), tsi_gfx_color(c3));
}

void ts_gfx_image_draw_triangle_lines(int64_t dst, double v1_x, double v1_y, double v2_x, double v2_y, double v3_x, double v3_y, int64_t color) {
    Vector2 v1_v;
    v1_v.x = (float)v1_x;
    v1_v.y = (float)v1_y;
    Vector2 v2_v;
    v2_v.x = (float)v2_x;
    v2_v.y = (float)v2_y;
    Vector2 v3_v;
    v3_v.x = (float)v3_x;
    v3_v.y = (float)v3_y;
    ImageDrawTriangleLines((Image *)(intptr_t)dst, v1_v, v2_v, v3_v, tsi_gfx_color(color));
}

void ts_gfx_image_draw_triangle_fan(int64_t dst, float *points, size_t points_len, int64_t pointCount, int64_t color) {
    (void)points_len;
    ImageDrawTriangleFan((Image *)(intptr_t)dst, (Vector2 *)(void *)points, (int)(pointCount), tsi_gfx_color(color));
}

void ts_gfx_image_draw_triangle_strip(int64_t dst, float *points, size_t points_len, int64_t pointCount, int64_t color) {
    (void)points_len;
    ImageDrawTriangleStrip((Image *)(intptr_t)dst, (Vector2 *)(void *)points, (int)(pointCount), tsi_gfx_color(color));
}

void ts_gfx_image_draw_rectangle(int64_t dst, int64_t posX, int64_t posY, int64_t width, int64_t height, int64_t color) {
    ImageDrawRectangle((Image *)(intptr_t)dst, (int)(posX), (int)(posY), (int)(width), (int)(height), tsi_gfx_color(color));
}

void ts_gfx_image_draw_rectangle_v(int64_t dst, double position_x, double position_y, double size_x, double size_y, int64_t color) {
    Vector2 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    Vector2 size_v;
    size_v.x = (float)size_x;
    size_v.y = (float)size_y;
    ImageDrawRectangleV((Image *)(intptr_t)dst, position_v, size_v, tsi_gfx_color(color));
}

void ts_gfx_image_draw_rectangle_rec(int64_t dst, double rec_x, double rec_y, double rec_width, double rec_height, int64_t color) {
    Rectangle rec_v;
    rec_v.x = (float)rec_x;
    rec_v.y = (float)rec_y;
    rec_v.width = (float)rec_width;
    rec_v.height = (float)rec_height;
    ImageDrawRectangleRec((Image *)(intptr_t)dst, rec_v, tsi_gfx_color(color));
}

void ts_gfx_image_draw_rectangle_pro(int64_t dst, double rec_x, double rec_y, double rec_width, double rec_height, double origin_x, double origin_y, double rotation, int64_t color) {
    Rectangle rec_v;
    rec_v.x = (float)rec_x;
    rec_v.y = (float)rec_y;
    rec_v.width = (float)rec_width;
    rec_v.height = (float)rec_height;
    Vector2 origin_v;
    origin_v.x = (float)origin_x;
    origin_v.y = (float)origin_y;
    ImageDrawRectanglePro((Image *)(intptr_t)dst, rec_v, origin_v, (float)rotation, tsi_gfx_color(color));
}

void ts_gfx_image_draw_rectangle_lines(int64_t dst, int64_t posX, int64_t posY, int64_t width, int64_t height, int64_t color) {
    ImageDrawRectangleLines((Image *)(intptr_t)dst, (int)(posX), (int)(posY), (int)(width), (int)(height), tsi_gfx_color(color));
}

void ts_gfx_image_draw_rectangle_lines_ex(int64_t dst, double rec_x, double rec_y, double rec_width, double rec_height, int64_t thick, int64_t color) {
    Rectangle rec_v;
    rec_v.x = (float)rec_x;
    rec_v.y = (float)rec_y;
    rec_v.width = (float)rec_width;
    rec_v.height = (float)rec_height;
    ImageDrawRectangleLinesEx((Image *)(intptr_t)dst, rec_v, (int)(thick), tsi_gfx_color(color));
}

void ts_gfx_image_draw_rectangle_gradient_ex(int64_t dst, double rec_x, double rec_y, double rec_width, double rec_height, int64_t col1, int64_t col2, int64_t col3, int64_t col4) {
    Rectangle rec_v;
    rec_v.x = (float)rec_x;
    rec_v.y = (float)rec_y;
    rec_v.width = (float)rec_width;
    rec_v.height = (float)rec_height;
    ImageDrawRectangleGradientEx((Image *)(intptr_t)dst, rec_v, tsi_gfx_color(col1), tsi_gfx_color(col2), tsi_gfx_color(col3), tsi_gfx_color(col4));
}

void ts_gfx_image_draw_circle(int64_t dst, int64_t centerX, int64_t centerY, int64_t radius, int64_t color) {
    ImageDrawCircle((Image *)(intptr_t)dst, (int)(centerX), (int)(centerY), (int)(radius), tsi_gfx_color(color));
}

void ts_gfx_image_draw_circle_v(int64_t dst, double center_x, double center_y, int64_t radius, int64_t color) {
    Vector2 center_v;
    center_v.x = (float)center_x;
    center_v.y = (float)center_y;
    ImageDrawCircleV((Image *)(intptr_t)dst, center_v, (int)(radius), tsi_gfx_color(color));
}

void ts_gfx_image_draw_circle_lines(int64_t dst, int64_t centerX, int64_t centerY, int64_t radius, int64_t color) {
    ImageDrawCircleLines((Image *)(intptr_t)dst, (int)(centerX), (int)(centerY), (int)(radius), tsi_gfx_color(color));
}

void ts_gfx_image_draw_circle_lines_v(int64_t dst, double center_x, double center_y, int64_t radius, int64_t color) {
    Vector2 center_v;
    center_v.x = (float)center_x;
    center_v.y = (float)center_y;
    ImageDrawCircleLinesV((Image *)(intptr_t)dst, center_v, (int)(radius), tsi_gfx_color(color));
}

void ts_gfx_image_draw_circle_gradient(int64_t dst, double center_x, double center_y, double radius, int64_t inner, int64_t outer) {
    Vector2 center_v;
    center_v.x = (float)center_x;
    center_v.y = (float)center_y;
    ImageDrawCircleGradient((Image *)(intptr_t)dst, center_v, (float)radius, tsi_gfx_color(inner), tsi_gfx_color(outer));
}

void ts_gfx_image_draw_image(int64_t dst, int64_t src, int64_t posX, int64_t posY, int64_t tint) {
    ImageDrawImage((Image *)(intptr_t)dst, *(Image *)(intptr_t)src, (int)(posX), (int)(posY), tsi_gfx_color(tint));
}

void ts_gfx_image_draw_image_ex(int64_t dst, int64_t src, double position_x, double position_y, double rotation, double scale, int64_t tint) {
    Vector2 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    ImageDrawImageEx((Image *)(intptr_t)dst, *(Image *)(intptr_t)src, position_v, (float)rotation, (float)scale, tsi_gfx_color(tint));
}

void ts_gfx_image_draw_image_rec(int64_t dst, int64_t src, double srcRec_x, double srcRec_y, double srcRec_width, double srcRec_height, double position_x, double position_y, int64_t tint) {
    Rectangle srcRec_v;
    srcRec_v.x = (float)srcRec_x;
    srcRec_v.y = (float)srcRec_y;
    srcRec_v.width = (float)srcRec_width;
    srcRec_v.height = (float)srcRec_height;
    Vector2 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    ImageDrawImageRec((Image *)(intptr_t)dst, *(Image *)(intptr_t)src, srcRec_v, position_v, tsi_gfx_color(tint));
}

void ts_gfx_image_draw_image_pro(int64_t dst, int64_t src, double srcRec_x, double srcRec_y, double srcRec_width, double srcRec_height, double dstRec_x, double dstRec_y, double dstRec_width, double dstRec_height, double origin_x, double origin_y, double rotation, int64_t tint) {
    Rectangle srcRec_v;
    srcRec_v.x = (float)srcRec_x;
    srcRec_v.y = (float)srcRec_y;
    srcRec_v.width = (float)srcRec_width;
    srcRec_v.height = (float)srcRec_height;
    Rectangle dstRec_v;
    dstRec_v.x = (float)dstRec_x;
    dstRec_v.y = (float)dstRec_y;
    dstRec_v.width = (float)dstRec_width;
    dstRec_v.height = (float)dstRec_height;
    Vector2 origin_v;
    origin_v.x = (float)origin_x;
    origin_v.y = (float)origin_y;
    ImageDrawImagePro((Image *)(intptr_t)dst, *(Image *)(intptr_t)src, srcRec_v, dstRec_v, origin_v, (float)rotation, tsi_gfx_color(tint));
}

void ts_gfx_image_draw_text(int64_t dst, const char *text, int64_t posX, int64_t posY, int64_t fontSize, int64_t color) {
    ImageDrawText((Image *)(intptr_t)dst, text, (int)(posX), (int)(posY), (int)(fontSize), tsi_gfx_color(color));
}

void ts_gfx_image_draw_text_ex(int64_t dst, int64_t font, const char *text, double position_x, double position_y, double fontSize, double spacing, int64_t tint) {
    Vector2 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    ImageDrawTextEx((Image *)(intptr_t)dst, *(Font *)(intptr_t)font, text, position_v, (float)fontSize, (float)spacing, tsi_gfx_color(tint));
}

void ts_gfx_image_draw_text_pro(int64_t dst, int64_t font, const char *text, double position_x, double position_y, double origin_x, double origin_y, double rotation, double fontSize, double spacing, int64_t tint) {
    Vector2 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    Vector2 origin_v;
    origin_v.x = (float)origin_x;
    origin_v.y = (float)origin_y;
    ImageDrawTextPro((Image *)(intptr_t)dst, *(Font *)(intptr_t)font, text, position_v, origin_v, (float)rotation, (float)fontSize, (float)spacing, tsi_gfx_color(tint));
}

void ts_gfx_load_texture(const char *fileName, double *out, size_t out_len) {
    Texture r = LoadTexture(fileName);
    if (r.id == 0) tsi_gfx_fail("LoadTexture");
    tsi_gfx_write_texture(out, out_len, r);
}

void ts_gfx_load_texture_from_image(int64_t image, double *out, size_t out_len) {
    Texture r = LoadTextureFromImage(*(Image *)(intptr_t)image);
    if (r.id == 0) tsi_gfx_fail("LoadTextureFromImage");
    tsi_gfx_write_texture(out, out_len, r);
}

void ts_gfx_load_texture_cubemap(int64_t image, int64_t layout, double *out, size_t out_len) {
    Texture r = LoadTextureCubemap(*(Image *)(intptr_t)image, (int)(layout));
    if (r.id == 0) tsi_gfx_fail("LoadTextureCubemap");
    tsi_gfx_write_texture(out, out_len, r);
}

void ts_gfx_load_render_texture(int64_t width, int64_t height, double *out, size_t out_len) {
    RenderTexture r = LoadRenderTexture((int)(width), (int)(height));
    if (r.id == 0) tsi_gfx_fail("LoadRenderTexture");
    tsi_gfx_write_render_texture(out, out_len, r);
}

void ts_gfx_load_render_texture_ex(int64_t width, int64_t height, int64_t format, double *out, size_t out_len) {
    RenderTexture r = LoadRenderTextureEx((int)(width), (int)(height), (int)(format));
    tsi_gfx_write_render_texture(out, out_len, r);
}

bool ts_gfx_is_texture_valid(int64_t texture_id, int64_t texture_width, int64_t texture_height, int64_t texture_mipmaps, int64_t texture_format) {
    Texture texture_v;
    texture_v.id = (unsigned int)texture_id;
    texture_v.width = (int)texture_width;
    texture_v.height = (int)texture_height;
    texture_v.mipmaps = (int)texture_mipmaps;
    texture_v.format = (int)texture_format;
    return IsTextureValid(texture_v);
}

void ts_gfx_unload_texture(int64_t texture_id, int64_t texture_width, int64_t texture_height, int64_t texture_mipmaps, int64_t texture_format) {
    Texture texture_v;
    texture_v.id = (unsigned int)texture_id;
    texture_v.width = (int)texture_width;
    texture_v.height = (int)texture_height;
    texture_v.mipmaps = (int)texture_mipmaps;
    texture_v.format = (int)texture_format;
    UnloadTexture(texture_v);
}

bool ts_gfx_is_render_texture_valid(double *target, size_t target_len) {
    RenderTexture target_v = tsi_gfx_read_render_texture(target, target_len);
    return IsRenderTextureValid(target_v);
}

void ts_gfx_unload_render_texture(double *target, size_t target_len) {
    RenderTexture target_v = tsi_gfx_read_render_texture(target, target_len);
    UnloadRenderTexture(target_v);
}

void ts_gfx_update_texture(int64_t texture_id, int64_t texture_width, int64_t texture_height, int64_t texture_mipmaps, int64_t texture_format, uint8_t *pixels, size_t pixels_len) {
    Texture texture_v;
    texture_v.id = (unsigned int)texture_id;
    texture_v.width = (int)texture_width;
    texture_v.height = (int)texture_height;
    texture_v.mipmaps = (int)texture_mipmaps;
    texture_v.format = (int)texture_format;
    (void)pixels_len;
    UpdateTexture(texture_v, (unsigned char *)(void *)pixels);
}

void ts_gfx_update_texture_rec(int64_t texture_id, int64_t texture_width, int64_t texture_height, int64_t texture_mipmaps, int64_t texture_format, double rec_x, double rec_y, double rec_width, double rec_height, uint8_t *pixels, size_t pixels_len) {
    Texture texture_v;
    texture_v.id = (unsigned int)texture_id;
    texture_v.width = (int)texture_width;
    texture_v.height = (int)texture_height;
    texture_v.mipmaps = (int)texture_mipmaps;
    texture_v.format = (int)texture_format;
    Rectangle rec_v;
    rec_v.x = (float)rec_x;
    rec_v.y = (float)rec_y;
    rec_v.width = (float)rec_width;
    rec_v.height = (float)rec_height;
    (void)pixels_len;
    UpdateTextureRec(texture_v, rec_v, (unsigned char *)(void *)pixels);
}

void ts_gfx_gen_texture_mipmaps(double *texture, size_t texture_len) {
    Texture texture_v = tsi_gfx_read_texture(texture, texture_len);
    GenTextureMipmaps(&texture_v);
    tsi_gfx_write_texture(texture, texture_len, texture_v);
}

void ts_gfx_set_texture_filter(int64_t texture_id, int64_t texture_width, int64_t texture_height, int64_t texture_mipmaps, int64_t texture_format, int64_t filter) {
    Texture texture_v;
    texture_v.id = (unsigned int)texture_id;
    texture_v.width = (int)texture_width;
    texture_v.height = (int)texture_height;
    texture_v.mipmaps = (int)texture_mipmaps;
    texture_v.format = (int)texture_format;
    SetTextureFilter(texture_v, (int)(filter));
}

void ts_gfx_set_texture_wrap(int64_t texture_id, int64_t texture_width, int64_t texture_height, int64_t texture_mipmaps, int64_t texture_format, int64_t wrap) {
    Texture texture_v;
    texture_v.id = (unsigned int)texture_id;
    texture_v.width = (int)texture_width;
    texture_v.height = (int)texture_height;
    texture_v.mipmaps = (int)texture_mipmaps;
    texture_v.format = (int)texture_format;
    SetTextureWrap(texture_v, (int)(wrap));
}

void ts_gfx_draw_texture(int64_t texture_id, int64_t texture_width, int64_t texture_height, int64_t texture_mipmaps, int64_t texture_format, int64_t posX, int64_t posY, int64_t tint) {
    Texture texture_v;
    texture_v.id = (unsigned int)texture_id;
    texture_v.width = (int)texture_width;
    texture_v.height = (int)texture_height;
    texture_v.mipmaps = (int)texture_mipmaps;
    texture_v.format = (int)texture_format;
    DrawTexture(texture_v, (int)(posX), (int)(posY), tsi_gfx_color(tint));
}

void ts_gfx_draw_texture_v(int64_t texture_id, int64_t texture_width, int64_t texture_height, int64_t texture_mipmaps, int64_t texture_format, double position_x, double position_y, int64_t tint) {
    Texture texture_v;
    texture_v.id = (unsigned int)texture_id;
    texture_v.width = (int)texture_width;
    texture_v.height = (int)texture_height;
    texture_v.mipmaps = (int)texture_mipmaps;
    texture_v.format = (int)texture_format;
    Vector2 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    DrawTextureV(texture_v, position_v, tsi_gfx_color(tint));
}

void ts_gfx_draw_texture_ex(int64_t texture_id, int64_t texture_width, int64_t texture_height, int64_t texture_mipmaps, int64_t texture_format, double position_x, double position_y, double rotation, double scale, int64_t tint) {
    Texture texture_v;
    texture_v.id = (unsigned int)texture_id;
    texture_v.width = (int)texture_width;
    texture_v.height = (int)texture_height;
    texture_v.mipmaps = (int)texture_mipmaps;
    texture_v.format = (int)texture_format;
    Vector2 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    DrawTextureEx(texture_v, position_v, (float)rotation, (float)scale, tsi_gfx_color(tint));
}

void ts_gfx_draw_texture_rec(int64_t texture_id, int64_t texture_width, int64_t texture_height, int64_t texture_mipmaps, int64_t texture_format, double rec_x, double rec_y, double rec_width, double rec_height, double position_x, double position_y, int64_t tint) {
    Texture texture_v;
    texture_v.id = (unsigned int)texture_id;
    texture_v.width = (int)texture_width;
    texture_v.height = (int)texture_height;
    texture_v.mipmaps = (int)texture_mipmaps;
    texture_v.format = (int)texture_format;
    Rectangle rec_v;
    rec_v.x = (float)rec_x;
    rec_v.y = (float)rec_y;
    rec_v.width = (float)rec_width;
    rec_v.height = (float)rec_height;
    Vector2 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    DrawTextureRec(texture_v, rec_v, position_v, tsi_gfx_color(tint));
}

void ts_gfx_draw_texture_pro(int64_t texture_id, int64_t texture_width, int64_t texture_height, int64_t texture_mipmaps, int64_t texture_format, double srcrec_x, double srcrec_y, double srcrec_width, double srcrec_height, double dstrec_x, double dstrec_y, double dstrec_width, double dstrec_height, double origin_x, double origin_y, double rotation, int64_t tint) {
    Texture texture_v;
    texture_v.id = (unsigned int)texture_id;
    texture_v.width = (int)texture_width;
    texture_v.height = (int)texture_height;
    texture_v.mipmaps = (int)texture_mipmaps;
    texture_v.format = (int)texture_format;
    Rectangle srcrec_v;
    srcrec_v.x = (float)srcrec_x;
    srcrec_v.y = (float)srcrec_y;
    srcrec_v.width = (float)srcrec_width;
    srcrec_v.height = (float)srcrec_height;
    Rectangle dstrec_v;
    dstrec_v.x = (float)dstrec_x;
    dstrec_v.y = (float)dstrec_y;
    dstrec_v.width = (float)dstrec_width;
    dstrec_v.height = (float)dstrec_height;
    Vector2 origin_v;
    origin_v.x = (float)origin_x;
    origin_v.y = (float)origin_y;
    DrawTexturePro(texture_v, srcrec_v, dstrec_v, origin_v, (float)rotation, tsi_gfx_color(tint));
}

void ts_gfx_draw_texture_n_patch(int64_t texture_id, int64_t texture_width, int64_t texture_height, int64_t texture_mipmaps, int64_t texture_format, double *nPatchInfo, size_t nPatchInfo_len, double dstrec_x, double dstrec_y, double dstrec_width, double dstrec_height, double origin_x, double origin_y, double rotation, int64_t tint) {
    Texture texture_v;
    texture_v.id = (unsigned int)texture_id;
    texture_v.width = (int)texture_width;
    texture_v.height = (int)texture_height;
    texture_v.mipmaps = (int)texture_mipmaps;
    texture_v.format = (int)texture_format;
    NPatchInfo nPatchInfo_v = tsi_gfx_read_n_patch_info(nPatchInfo, nPatchInfo_len);
    Rectangle dstrec_v;
    dstrec_v.x = (float)dstrec_x;
    dstrec_v.y = (float)dstrec_y;
    dstrec_v.width = (float)dstrec_width;
    dstrec_v.height = (float)dstrec_height;
    Vector2 origin_v;
    origin_v.x = (float)origin_x;
    origin_v.y = (float)origin_y;
    DrawTextureNPatch(texture_v, nPatchInfo_v, dstrec_v, origin_v, (float)rotation, tsi_gfx_color(tint));
}

bool ts_gfx_color_is_equal(int64_t col1, int64_t col2) {
    return ColorIsEqual(tsi_gfx_color(col1), tsi_gfx_color(col2));
}

int64_t ts_gfx_fade(int64_t color, double alpha) {
    return tsi_gfx_color_out(Fade(tsi_gfx_color(color), (float)alpha));
}

int64_t ts_gfx_color_to_int(int64_t color) {
    return (int64_t)(ColorToInt(tsi_gfx_color(color)));
}

void ts_gfx_color_normalize(int64_t color, double *out, size_t out_len) {
    Vector4 r = ColorNormalize(tsi_gfx_color(color));
    tsi_gfx_write_vector4(out, out_len, r);
}

int64_t ts_gfx_color_from_normalized(double normalized_x, double normalized_y, double normalized_z, double normalized_w) {
    Vector4 normalized_v;
    normalized_v.x = (float)normalized_x;
    normalized_v.y = (float)normalized_y;
    normalized_v.z = (float)normalized_z;
    normalized_v.w = (float)normalized_w;
    return tsi_gfx_color_out(ColorFromNormalized(normalized_v));
}

void ts_gfx_color_to_hsv(int64_t color, double *out, size_t out_len) {
    Vector3 r = ColorToHSV(tsi_gfx_color(color));
    tsi_gfx_write_vector3(out, out_len, r);
}

int64_t ts_gfx_color_from_hsv(double hue, double saturation, double value) {
    return tsi_gfx_color_out(ColorFromHSV((float)hue, (float)saturation, (float)value));
}

int64_t ts_gfx_color_tint(int64_t color, int64_t tint) {
    return tsi_gfx_color_out(ColorTint(tsi_gfx_color(color), tsi_gfx_color(tint)));
}

int64_t ts_gfx_color_brightness(int64_t color, double factor) {
    return tsi_gfx_color_out(ColorBrightness(tsi_gfx_color(color), (float)factor));
}

int64_t ts_gfx_color_contrast(int64_t color, double contrast) {
    return tsi_gfx_color_out(ColorContrast(tsi_gfx_color(color), (float)contrast));
}

int64_t ts_gfx_color_alpha(int64_t color, double alpha) {
    return tsi_gfx_color_out(ColorAlpha(tsi_gfx_color(color), (float)alpha));
}

int64_t ts_gfx_color_alpha_blend(int64_t dst, int64_t src, int64_t tint) {
    return tsi_gfx_color_out(ColorAlphaBlend(tsi_gfx_color(dst), tsi_gfx_color(src), tsi_gfx_color(tint)));
}

int64_t ts_gfx_color_lerp(int64_t color1, int64_t color2, double factor) {
    return tsi_gfx_color_out(ColorLerp(tsi_gfx_color(color1), tsi_gfx_color(color2), (float)factor));
}

int64_t ts_gfx_get_color(int64_t hexValue) {
    return tsi_gfx_color_out(GetColor((unsigned int)(hexValue)));
}

int64_t ts_gfx_get_pixel_color(uint8_t *srcPtr, size_t srcPtr_len, int64_t format) {
    (void)srcPtr_len;
    return tsi_gfx_color_out(GetPixelColor((unsigned char *)(void *)srcPtr, (int)(format)));
}

void ts_gfx_set_pixel_color(uint8_t *dstPtr, size_t dstPtr_len, int64_t color, int64_t format) {
    (void)dstPtr_len;
    SetPixelColor((unsigned char *)(void *)dstPtr, tsi_gfx_color(color), (int)(format));
}

int64_t ts_gfx_get_pixel_data_size(int64_t width, int64_t height, int64_t format) {
    return (int64_t)(GetPixelDataSize((int)(width), (int)(height), (int)(format)));
}

// The fields of the structs raylib keeps behind a handle. A pointer one
// answers is borrowed: it points into what the outer handle owns.

int64_t ts_gfx_get_image_width(int64_t h) {
    return (int64_t)(((Image *)(intptr_t)h)->width);
}

void ts_gfx_set_image_width(int64_t h, int64_t v) {
    ((Image *)(intptr_t)h)->width = (int)v;
}

int64_t ts_gfx_get_image_height(int64_t h) {
    return (int64_t)(((Image *)(intptr_t)h)->height);
}

void ts_gfx_set_image_height(int64_t h, int64_t v) {
    ((Image *)(intptr_t)h)->height = (int)v;
}

int64_t ts_gfx_get_image_mipmaps(int64_t h) {
    return (int64_t)(((Image *)(intptr_t)h)->mipmaps);
}

void ts_gfx_set_image_mipmaps(int64_t h, int64_t v) {
    ((Image *)(intptr_t)h)->mipmaps = (int)v;
}

int64_t ts_gfx_get_image_format(int64_t h) {
    return (int64_t)(((Image *)(intptr_t)h)->format);
}

void ts_gfx_set_image_format(int64_t h, int64_t v) {
    ((Image *)(intptr_t)h)->format = (int)v;
}
