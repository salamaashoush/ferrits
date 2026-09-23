// `tsllvm:raylib/gl`, one wrapper per raylib entry point in it.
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

void ts_gfx_rl_matrix_mode(int64_t mode) {
    rlMatrixMode((int)(mode));
}

void ts_gfx_rl_push_matrix(void) {
    rlPushMatrix();
}

void ts_gfx_rl_pop_matrix(void) {
    rlPopMatrix();
}

void ts_gfx_rl_load_identity(void) {
    rlLoadIdentity();
}

void ts_gfx_rl_translatef(double x, double y, double z) {
    rlTranslatef((float)x, (float)y, (float)z);
}

void ts_gfx_rl_rotatef(double angle, double x, double y, double z) {
    rlRotatef((float)angle, (float)x, (float)y, (float)z);
}

void ts_gfx_rl_scalef(double x, double y, double z) {
    rlScalef((float)x, (float)y, (float)z);
}

void ts_gfx_rl_mult_matrixf(TsArray *matf) {
    rlMultMatrixf((float *)tsi_gfx_data(matf));
}

void ts_gfx_rl_frustum(double left, double right, double bottom, double top, double znear, double zfar) {
    rlFrustum((double)left, (double)right, (double)bottom, (double)top, (double)znear, (double)zfar);
}

void ts_gfx_rl_ortho(double left, double right, double bottom, double top, double znear, double zfar) {
    rlOrtho((double)left, (double)right, (double)bottom, (double)top, (double)znear, (double)zfar);
}

void ts_gfx_rl_viewport(int64_t x, int64_t y, int64_t width, int64_t height) {
    rlViewport((int)(x), (int)(y), (int)(width), (int)(height));
}

void ts_gfx_rl_set_clip_planes(double nearPlane, double farPlane) {
    rlSetClipPlanes((double)nearPlane, (double)farPlane);
}

double ts_gfx_rl_get_cull_distance_near(void) {
    return (double)(rlGetCullDistanceNear());
}

double ts_gfx_rl_get_cull_distance_far(void) {
    return (double)(rlGetCullDistanceFar());
}

void ts_gfx_rl_begin(int64_t mode) {
    rlBegin((int)(mode));
}

void ts_gfx_rl_end(void) {
    rlEnd();
}

void ts_gfx_rl_vertex2i(int64_t x, int64_t y) {
    rlVertex2i((int)(x), (int)(y));
}

void ts_gfx_rl_vertex2f(double x, double y) {
    rlVertex2f((float)x, (float)y);
}

void ts_gfx_rl_vertex3f(double x, double y, double z) {
    rlVertex3f((float)x, (float)y, (float)z);
}

void ts_gfx_rl_tex_coord2f(double x, double y) {
    rlTexCoord2f((float)x, (float)y);
}

void ts_gfx_rl_normal3f(double x, double y, double z) {
    rlNormal3f((float)x, (float)y, (float)z);
}

void ts_gfx_rl_color4ub(int64_t r, int64_t g, int64_t b, int64_t a) {
    rlColor4ub((unsigned char)(r), (unsigned char)(g), (unsigned char)(b), (unsigned char)(a));
}

void ts_gfx_rl_color3f(double x, double y, double z) {
    rlColor3f((float)x, (float)y, (float)z);
}

void ts_gfx_rl_color4f(double x, double y, double z, double w) {
    rlColor4f((float)x, (float)y, (float)z, (float)w);
}

int32_t ts_gfx_rl_enable_vertex_array(int64_t vaoId) {
    return rlEnableVertexArray((unsigned int)(vaoId)) ? 1 : 0;
}

void ts_gfx_rl_disable_vertex_array(void) {
    rlDisableVertexArray();
}

void ts_gfx_rl_enable_vertex_buffer(int64_t id) {
    rlEnableVertexBuffer((unsigned int)(id));
}

void ts_gfx_rl_disable_vertex_buffer(void) {
    rlDisableVertexBuffer();
}

void ts_gfx_rl_enable_vertex_buffer_element(int64_t id) {
    rlEnableVertexBufferElement((unsigned int)(id));
}

void ts_gfx_rl_disable_vertex_buffer_element(void) {
    rlDisableVertexBufferElement();
}

void ts_gfx_rl_enable_vertex_attribute(int64_t index) {
    rlEnableVertexAttribute((unsigned int)(index));
}

void ts_gfx_rl_disable_vertex_attribute(int64_t index) {
    rlDisableVertexAttribute((unsigned int)(index));
}

void ts_gfx_rl_enable_state_pointer(int64_t vertexAttribType, TsArray *buffer) {
    rlEnableStatePointer((int)(vertexAttribType), (unsigned char *)tsi_gfx_data(buffer));
}

void ts_gfx_rl_disable_state_pointer(int64_t vertexAttribType) {
    rlDisableStatePointer((int)(vertexAttribType));
}

void ts_gfx_rl_active_texture_slot(int64_t slot) {
    rlActiveTextureSlot((int)(slot));
}

void ts_gfx_rl_enable_texture(int64_t id) {
    rlEnableTexture((unsigned int)(id));
}

void ts_gfx_rl_disable_texture(void) {
    rlDisableTexture();
}

void ts_gfx_rl_enable_texture_cubemap(int64_t id) {
    rlEnableTextureCubemap((unsigned int)(id));
}

void ts_gfx_rl_disable_texture_cubemap(void) {
    rlDisableTextureCubemap();
}

void ts_gfx_rl_texture_parameters(int64_t id, int64_t param, int64_t value) {
    rlTextureParameters((unsigned int)(id), (int)(param), (int)(value));
}

void ts_gfx_rl_cubemap_parameters(int64_t id, int64_t param, int64_t value) {
    rlCubemapParameters((unsigned int)(id), (int)(param), (int)(value));
}

void ts_gfx_rl_enable_shader(int64_t id) {
    rlEnableShader((unsigned int)(id));
}

void ts_gfx_rl_disable_shader(void) {
    rlDisableShader();
}

void ts_gfx_rl_enable_framebuffer(int64_t id) {
    rlEnableFramebuffer((unsigned int)(id));
}

void ts_gfx_rl_disable_framebuffer(void) {
    rlDisableFramebuffer();
}

int64_t ts_gfx_rl_get_active_framebuffer(void) {
    return (int64_t)(rlGetActiveFramebuffer());
}

void ts_gfx_rl_active_draw_buffers(int64_t count) {
    rlActiveDrawBuffers((int)(count));
}

void ts_gfx_rl_blit_framebuffer(int64_t srcX, int64_t srcY, int64_t srcWidth, int64_t srcHeight, int64_t dstX, int64_t dstY, int64_t dstWidth, int64_t dstHeight, int64_t bufferMask) {
    rlBlitFramebuffer((int)(srcX), (int)(srcY), (int)(srcWidth), (int)(srcHeight), (int)(dstX), (int)(dstY), (int)(dstWidth), (int)(dstHeight), (int)(bufferMask));
}

void ts_gfx_rl_bind_framebuffer(int64_t target, int64_t framebuffer) {
    rlBindFramebuffer((unsigned int)(target), (unsigned int)(framebuffer));
}

void ts_gfx_rl_enable_color_blend(void) {
    rlEnableColorBlend();
}

void ts_gfx_rl_disable_color_blend(void) {
    rlDisableColorBlend();
}

void ts_gfx_rl_enable_depth_test(void) {
    rlEnableDepthTest();
}

void ts_gfx_rl_disable_depth_test(void) {
    rlDisableDepthTest();
}

void ts_gfx_rl_enable_depth_mask(void) {
    rlEnableDepthMask();
}

void ts_gfx_rl_disable_depth_mask(void) {
    rlDisableDepthMask();
}

void ts_gfx_rl_enable_backface_culling(void) {
    rlEnableBackfaceCulling();
}

void ts_gfx_rl_disable_backface_culling(void) {
    rlDisableBackfaceCulling();
}

void ts_gfx_rl_color_mask(int32_t r, int32_t g, int32_t b, int32_t a) {
    rlColorMask((r != 0), (g != 0), (b != 0), (a != 0));
}

void ts_gfx_rl_set_cull_face(int64_t mode) {
    rlSetCullFace((int)(mode));
}

void ts_gfx_rl_enable_scissor_test(void) {
    rlEnableScissorTest();
}

void ts_gfx_rl_disable_scissor_test(void) {
    rlDisableScissorTest();
}

void ts_gfx_rl_scissor(int64_t x, int64_t y, int64_t width, int64_t height) {
    rlScissor((int)(x), (int)(y), (int)(width), (int)(height));
}

void ts_gfx_rl_enable_point_mode(void) {
    rlEnablePointMode();
}

void ts_gfx_rl_disable_point_mode(void) {
    rlDisablePointMode();
}

void ts_gfx_rl_set_point_size(double size) {
    rlSetPointSize((float)size);
}

double ts_gfx_rl_get_point_size(void) {
    return (double)(rlGetPointSize());
}

void ts_gfx_rl_enable_wire_mode(void) {
    rlEnableWireMode();
}

void ts_gfx_rl_disable_wire_mode(void) {
    rlDisableWireMode();
}

void ts_gfx_rl_set_line_width(double width) {
    rlSetLineWidth((float)width);
}

double ts_gfx_rl_get_line_width(void) {
    return (double)(rlGetLineWidth());
}

void ts_gfx_rl_enable_smooth_lines(void) {
    rlEnableSmoothLines();
}

void ts_gfx_rl_disable_smooth_lines(void) {
    rlDisableSmoothLines();
}

void ts_gfx_rl_enable_stereo_render(void) {
    rlEnableStereoRender();
}

void ts_gfx_rl_disable_stereo_render(void) {
    rlDisableStereoRender();
}

int32_t ts_gfx_rl_is_stereo_render_enabled(void) {
    return rlIsStereoRenderEnabled() ? 1 : 0;
}

void ts_gfx_rl_clear_color(int64_t r, int64_t g, int64_t b, int64_t a) {
    rlClearColor((unsigned char)(r), (unsigned char)(g), (unsigned char)(b), (unsigned char)(a));
}

void ts_gfx_rl_clear_screen_buffers(void) {
    rlClearScreenBuffers();
}

void ts_gfx_rl_check_errors(void) {
    rlCheckErrors();
}

void ts_gfx_rl_set_blend_mode(int64_t mode) {
    rlSetBlendMode((int)(mode));
}

void ts_gfx_rl_set_blend_factors(int64_t glSrcFactor, int64_t glDstFactor, int64_t glEquation) {
    rlSetBlendFactors((int)(glSrcFactor), (int)(glDstFactor), (int)(glEquation));
}

void ts_gfx_rl_set_blend_factors_separate(int64_t glSrcRGB, int64_t glDstRGB, int64_t glSrcAlpha, int64_t glDstAlpha, int64_t glEqRGB, int64_t glEqAlpha) {
    rlSetBlendFactorsSeparate((int)(glSrcRGB), (int)(glDstRGB), (int)(glSrcAlpha), (int)(glDstAlpha), (int)(glEqRGB), (int)(glEqAlpha));
}

void ts_gfx_rlgl_init(int64_t width, int64_t height) {
    rlglInit((int)(width), (int)(height));
}

void ts_gfx_rlgl_close(void) {
    rlglClose();
}

void ts_gfx_rl_load_extensions(TsArray *loader) {
    rlLoadExtensions((unsigned char *)tsi_gfx_data(loader));
}

int64_t ts_gfx_rl_get_version(void) {
    return (int64_t)(rlGetVersion());
}

void ts_gfx_rl_set_framebuffer_width(int64_t width) {
    rlSetFramebufferWidth((int)(width));
}

int64_t ts_gfx_rl_get_framebuffer_width(void) {
    return (int64_t)(rlGetFramebufferWidth());
}

void ts_gfx_rl_set_framebuffer_height(int64_t height) {
    rlSetFramebufferHeight((int)(height));
}

int64_t ts_gfx_rl_get_framebuffer_height(void) {
    return (int64_t)(rlGetFramebufferHeight());
}

int64_t ts_gfx_rl_get_texture_id_default(void) {
    return (int64_t)(rlGetTextureIdDefault());
}

int64_t ts_gfx_rl_get_shader_id_default(void) {
    return (int64_t)(rlGetShaderIdDefault());
}

int64_t ts_gfx_rl_load_render_batch(int64_t numBuffers, int64_t bufferElements) {
    rlRenderBatch r = rlLoadRenderBatch((int)(numBuffers), (int)(bufferElements));
    return tsi_gfx_box(&r, sizeof r);
}

void ts_gfx_rl_unload_render_batch(int64_t batch) {
    rlUnloadRenderBatch(*(rlRenderBatch *)(intptr_t)batch);
}

void ts_gfx_rl_draw_render_batch(int64_t batch) {
    rlDrawRenderBatch((rlRenderBatch *)(intptr_t)batch);
}

void ts_gfx_rl_set_render_batch_active(int64_t batch) {
    rlSetRenderBatchActive((rlRenderBatch *)(intptr_t)batch);
}

void ts_gfx_rl_draw_render_batch_active(void) {
    rlDrawRenderBatchActive();
}

int32_t ts_gfx_rl_check_render_batch_limit(int64_t vCount) {
    return rlCheckRenderBatchLimit((int)(vCount)) ? 1 : 0;
}

void ts_gfx_rl_set_texture(int64_t id) {
    rlSetTexture((unsigned int)(id));
}

int64_t ts_gfx_rl_load_vertex_array(void) {
    return (int64_t)(rlLoadVertexArray());
}

int64_t ts_gfx_rl_load_vertex_buffer(TsArray *buffer, int64_t size, int32_t dynamic) {
    return (int64_t)(rlLoadVertexBuffer((unsigned char *)tsi_gfx_data(buffer), (int)(size), (dynamic != 0)));
}

int64_t ts_gfx_rl_load_vertex_buffer_element(TsArray *buffer, int64_t size, int32_t dynamic) {
    return (int64_t)(rlLoadVertexBufferElement((unsigned char *)tsi_gfx_data(buffer), (int)(size), (dynamic != 0)));
}

void ts_gfx_rl_update_vertex_buffer(int64_t bufferId, TsArray *data, int64_t dataSize, int64_t offset) {
    rlUpdateVertexBuffer((unsigned int)(bufferId), (unsigned char *)tsi_gfx_data(data), (int)(dataSize), (int)(offset));
}

void ts_gfx_rl_update_vertex_buffer_elements(int64_t id, TsArray *data, int64_t dataSize, int64_t offset) {
    rlUpdateVertexBufferElements((unsigned int)(id), (unsigned char *)tsi_gfx_data(data), (int)(dataSize), (int)(offset));
}

void ts_gfx_rl_unload_vertex_array(int64_t vaoId) {
    rlUnloadVertexArray((unsigned int)(vaoId));
}

void ts_gfx_rl_unload_vertex_buffer(int64_t vboId) {
    rlUnloadVertexBuffer((unsigned int)(vboId));
}

void ts_gfx_rl_set_vertex_attribute(int64_t index, int64_t compSize, int64_t type, int32_t normalized, int64_t stride, int64_t offset) {
    rlSetVertexAttribute((unsigned int)(index), (int)(compSize), (int)(type), (normalized != 0), (int)(stride), (int)(offset));
}

void ts_gfx_rl_set_vertex_attribute_divisor(int64_t index, int64_t divisor) {
    rlSetVertexAttributeDivisor((unsigned int)(index), (int)(divisor));
}

void ts_gfx_rl_set_vertex_attribute_default(int64_t locIndex, TsArray *value, int64_t attribType, int64_t count) {
    rlSetVertexAttributeDefault((int)(locIndex), (unsigned char *)tsi_gfx_data(value), (int)(attribType), (int)(count));
}

void ts_gfx_rl_draw_vertex_array(int64_t offset, int64_t count) {
    rlDrawVertexArray((int)(offset), (int)(count));
}

void ts_gfx_rl_draw_vertex_array_elements(int64_t offset, int64_t count, TsArray *buffer) {
    rlDrawVertexArrayElements((int)(offset), (int)(count), (unsigned char *)tsi_gfx_data(buffer));
}

void ts_gfx_rl_draw_vertex_array_instanced(int64_t offset, int64_t count, int64_t instances) {
    rlDrawVertexArrayInstanced((int)(offset), (int)(count), (int)(instances));
}

void ts_gfx_rl_draw_vertex_array_elements_instanced(int64_t offset, int64_t count, TsArray *buffer, int64_t instances) {
    rlDrawVertexArrayElementsInstanced((int)(offset), (int)(count), (unsigned char *)tsi_gfx_data(buffer), (int)(instances));
}

int64_t ts_gfx_rl_load_texture(TsArray *data, int64_t width, int64_t height, int64_t format, int64_t mipmapCount) {
    return (int64_t)(rlLoadTexture((unsigned char *)tsi_gfx_data(data), (int)(width), (int)(height), (int)(format), (int)(mipmapCount)));
}

int64_t ts_gfx_rl_load_texture_depth(int64_t width, int64_t height, int32_t useRenderBuffer) {
    return (int64_t)(rlLoadTextureDepth((int)(width), (int)(height), (useRenderBuffer != 0)));
}

int64_t ts_gfx_rl_load_texture_cubemap(TsArray *data, int64_t size, int64_t format, int64_t mipmapCount) {
    return (int64_t)(rlLoadTextureCubemap((unsigned char *)tsi_gfx_data(data), (int)(size), (int)(format), (int)(mipmapCount)));
}

void ts_gfx_rl_update_texture(int64_t id, int64_t offsetX, int64_t offsetY, int64_t width, int64_t height, int64_t format, TsArray *data) {
    rlUpdateTexture((unsigned int)(id), (int)(offsetX), (int)(offsetY), (int)(width), (int)(height), (int)(format), (unsigned char *)tsi_gfx_data(data));
}

void ts_gfx_rl_get_gl_texture_formats(int64_t format, TsArray *glInternalFormat, TsArray *glFormat, TsArray *glType) {
    rlGetGlTextureFormats((int)(format), (unsigned int *)tsi_gfx_data(glInternalFormat), (unsigned int *)tsi_gfx_data(glFormat), (unsigned int *)tsi_gfx_data(glType));
}

TsString *ts_gfx_rl_get_pixel_format_name(int64_t format) {
    return tsi_gfx_str(rlGetPixelFormatName((unsigned int)(format)));
}

void ts_gfx_rl_unload_texture(int64_t id) {
    rlUnloadTexture((unsigned int)(id));
}

void ts_gfx_rl_gen_texture_mipmaps(int64_t id, int64_t width, int64_t height, int64_t format, TsArray *mipmaps) {
    rlGenTextureMipmaps((unsigned int)(id), (int)(width), (int)(height), (int)(format), (int *)tsi_gfx_data(mipmaps));
}

int64_t ts_gfx_rl_load_framebuffer(void) {
    return (int64_t)(rlLoadFramebuffer());
}

void ts_gfx_rl_framebuffer_attach(int64_t id, int64_t texId, int64_t attachType, int64_t texType, int64_t mipLevel) {
    rlFramebufferAttach((unsigned int)(id), (unsigned int)(texId), (int)(attachType), (int)(texType), (int)(mipLevel));
}

int32_t ts_gfx_rl_framebuffer_complete(int64_t id) {
    return rlFramebufferComplete((unsigned int)(id)) ? 1 : 0;
}

void ts_gfx_rl_unload_framebuffer(int64_t id) {
    rlUnloadFramebuffer((unsigned int)(id));
}

void ts_gfx_rl_copy_framebuffer(int64_t x, int64_t y, int64_t width, int64_t height, int64_t format, TsArray *pixels) {
    rlCopyFramebuffer((int)(x), (int)(y), (int)(width), (int)(height), (int)(format), (unsigned char *)tsi_gfx_data(pixels));
}

void ts_gfx_rl_resize_framebuffer(int64_t width, int64_t height) {
    rlResizeFramebuffer((int)(width), (int)(height));
}

int64_t ts_gfx_rl_load_shader(TsString *code, int64_t type) {
    return (int64_t)(rlLoadShader(tsi_cstr(code), (int)(type)));
}

int64_t ts_gfx_rl_load_shader_program(TsString *vsCode, TsString *fsCode) {
    return (int64_t)(rlLoadShaderProgram(tsi_cstr(vsCode), tsi_cstr(fsCode)));
}

int64_t ts_gfx_rl_load_shader_program_ex(int64_t vsId, int64_t fsId) {
    return (int64_t)(rlLoadShaderProgramEx((unsigned int)(vsId), (unsigned int)(fsId)));
}

int64_t ts_gfx_rl_load_shader_program_compute(int64_t csId) {
    return (int64_t)(rlLoadShaderProgramCompute((unsigned int)(csId)));
}

void ts_gfx_rl_unload_shader(int64_t id) {
    rlUnloadShader((unsigned int)(id));
}

void ts_gfx_rl_unload_shader_program(int64_t id) {
    rlUnloadShaderProgram((unsigned int)(id));
}

int64_t ts_gfx_rl_get_location_uniform(int64_t id, TsString *uniformName) {
    return (int64_t)(rlGetLocationUniform((unsigned int)(id), tsi_cstr(uniformName)));
}

int64_t ts_gfx_rl_get_location_attrib(int64_t id, TsString *attribName) {
    return (int64_t)(rlGetLocationAttrib((unsigned int)(id), tsi_cstr(attribName)));
}

void ts_gfx_rl_set_uniform(int64_t locIndex, TsArray *value, int64_t uniformType, int64_t count) {
    rlSetUniform((int)(locIndex), (unsigned char *)tsi_gfx_data(value), (int)(uniformType), (int)(count));
}

void ts_gfx_rl_set_uniform_matrix(int64_t locIndex, TsArray *mat) {
    Matrix mat_v = tsi_gfx_read_matrix(mat);
    rlSetUniformMatrix((int)(locIndex), mat_v);
}

void ts_gfx_rl_set_uniform_matrices(int64_t locIndex, TsArray *mat, int64_t count) {
    rlSetUniformMatrices((int)(locIndex), (Matrix *)tsi_gfx_data(mat), (int)(count));
}

void ts_gfx_rl_set_uniform_sampler(int64_t locIndex, int64_t textureId) {
    rlSetUniformSampler((int)(locIndex), (unsigned int)(textureId));
}

void ts_gfx_rl_set_shader(int64_t id, TsArray *locs) {
    rlSetShader((unsigned int)(id), (int *)tsi_gfx_data(locs));
}

void ts_gfx_rl_compute_shader_dispatch(int64_t groupX, int64_t groupY, int64_t groupZ) {
    rlComputeShaderDispatch((unsigned int)(groupX), (unsigned int)(groupY), (unsigned int)(groupZ));
}

int64_t ts_gfx_rl_load_shader_buffer(int64_t size, TsArray *data, int64_t usageHint) {
    return (int64_t)(rlLoadShaderBuffer((unsigned int)(size), (unsigned char *)tsi_gfx_data(data), (int)(usageHint)));
}

void ts_gfx_rl_unload_shader_buffer(int64_t ssboId) {
    rlUnloadShaderBuffer((unsigned int)(ssboId));
}

void ts_gfx_rl_update_shader_buffer(int64_t id, TsArray *data, int64_t dataSize, int64_t offset) {
    rlUpdateShaderBuffer((unsigned int)(id), (unsigned char *)tsi_gfx_data(data), (unsigned int)(dataSize), (unsigned int)(offset));
}

void ts_gfx_rl_bind_shader_buffer(int64_t id, int64_t index) {
    rlBindShaderBuffer((unsigned int)(id), (unsigned int)(index));
}

void ts_gfx_rl_read_shader_buffer(int64_t id, TsArray *dest, int64_t count, int64_t offset) {
    rlReadShaderBuffer((unsigned int)(id), (unsigned char *)tsi_gfx_data(dest), (unsigned int)(count), (unsigned int)(offset));
}

void ts_gfx_rl_copy_shader_buffer(int64_t destId, int64_t srcId, int64_t destOffset, int64_t srcOffset, int64_t count) {
    rlCopyShaderBuffer((unsigned int)(destId), (unsigned int)(srcId), (unsigned int)(destOffset), (unsigned int)(srcOffset), (unsigned int)(count));
}

int64_t ts_gfx_rl_get_shader_buffer_size(int64_t id) {
    return (int64_t)(rlGetShaderBufferSize((unsigned int)(id)));
}

void ts_gfx_rl_bind_image_texture(int64_t id, int64_t index, int64_t format, int32_t readonly) {
    rlBindImageTexture((unsigned int)(id), (unsigned int)(index), (int)(format), (readonly != 0));
}

void ts_gfx_rl_get_matrix_modelview(TsArray *out) {
    Matrix r = rlGetMatrixModelview();
    tsi_gfx_write_matrix(out, r);
}

void ts_gfx_rl_get_matrix_projection(TsArray *out) {
    Matrix r = rlGetMatrixProjection();
    tsi_gfx_write_matrix(out, r);
}

void ts_gfx_rl_get_matrix_transform(TsArray *out) {
    Matrix r = rlGetMatrixTransform();
    tsi_gfx_write_matrix(out, r);
}

void ts_gfx_rl_get_matrix_projection_stereo(int64_t eye, TsArray *out) {
    Matrix r = rlGetMatrixProjectionStereo((int)(eye));
    tsi_gfx_write_matrix(out, r);
}

void ts_gfx_rl_get_matrix_view_offset_stereo(int64_t eye, TsArray *out) {
    Matrix r = rlGetMatrixViewOffsetStereo((int)(eye));
    tsi_gfx_write_matrix(out, r);
}

void ts_gfx_rl_set_matrix_projection(TsArray *proj) {
    Matrix proj_v = tsi_gfx_read_matrix(proj);
    rlSetMatrixProjection(proj_v);
}

void ts_gfx_rl_set_matrix_modelview(TsArray *view) {
    Matrix view_v = tsi_gfx_read_matrix(view);
    rlSetMatrixModelview(view_v);
}

void ts_gfx_rl_set_matrix_projection_stereo(TsArray *right, TsArray *left) {
    Matrix right_v = tsi_gfx_read_matrix(right);
    Matrix left_v = tsi_gfx_read_matrix(left);
    rlSetMatrixProjectionStereo(right_v, left_v);
}

void ts_gfx_rl_set_matrix_view_offset_stereo(TsArray *right, TsArray *left) {
    Matrix right_v = tsi_gfx_read_matrix(right);
    Matrix left_v = tsi_gfx_read_matrix(left);
    rlSetMatrixViewOffsetStereo(right_v, left_v);
}

void ts_gfx_rl_load_draw_cube(void) {
    rlLoadDrawCube();
}

void ts_gfx_rl_load_draw_quad(void) {
    rlLoadDrawQuad();
}
