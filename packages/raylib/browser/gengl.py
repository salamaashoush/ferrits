#!/usr/bin/env python3
"""Writes `GLES3/gl3.h`, the GL a browser build imports from the page.

rlgl under `GRAPHICS_API_OPENGL_ES3` includes `<GLES3/gl3.h>` and calls 94
`gl*` functions through it. On a desktop those come from a driver; in a page
they are WebGL 2, which is JavaScript, and a WebAssembly module reaches
JavaScript through an import. So each of the 94 is declared here as one,
under the module `gl`, and `ferrits.js` supplies them over a
`WebGL2RenderingContext`. Nothing is loaded and nothing is looked up at run
time: a `gl*` call is a `call` to an import.

The signatures and the enumerations come from `external/glad_gles2.h`,
which raylib vendors for the desktop GLES loader it never uses here; eight
functions and twenty enumerations are OpenGL ES 3.0's or an extension's,
which that header stops short of, and are written below. Which names are needed is read off
raylib itself: preprocess `rcore.c` under `PLATFORM_WEB` and
`GRAPHICS_API_OPENGL_ES3` and take every `gl*(` and `GL_*` in what comes
out, which is what `FUNCTIONS` and `ENUMS` hold.

`glGetString` answers a pointer, and a page cannot hand one out: it is the
one function written as an inline over an import that copies into a
buffer this side owns.

Run from anywhere:  python3 runtime/browser/gengl.py
"""

import os
import re

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
GLAD = os.path.join(ROOT, "runtime", "vendor", "raylib", "external", "glad_gles2.h")
OUT = os.path.join(ROOT, "runtime", "browser", "GLES3", "gl3.h")

FUNCTIONS = """
glActiveTexture glAttachShader glBindAttribLocation glBindBuffer glBindFramebuffer
glBindRenderbuffer glBindTexture glBindVertexArray glBlendEquation
glBlendEquationSeparate glBlendFunc glBlendFuncSeparate glBlitFramebuffer
glBufferData glBufferSubData glCheckFramebufferStatus glClear glClearColor
glClearDepthf glColorMask glCompileShader glCompressedTexImage2D glCreateProgram
glCreateShader glCullFace glDeleteBuffers glDeleteFramebuffers glDeleteProgram
glDeleteRenderbuffers glDeleteShader glDeleteTextures glDeleteVertexArrays
glDepthFunc glDepthMask glDetachShader glDisable glDisableVertexAttribArray
glDrawArrays glDrawArraysInstanced glDrawBuffers glDrawElements
glDrawElementsInstanced glEnable glEnableVertexAttribArray
glFramebufferRenderbuffer glFramebufferTexture2D glFrontFace glGenBuffers
glGenerateMipmap glGenFramebuffers glGenRenderbuffers glGenTextures
glGenVertexArrays glGetAttribLocation glGetError glGetFloatv
glGetFramebufferAttachmentParameteriv glGetIntegerv glGetProgramInfoLog
glGetProgramiv glGetShaderInfoLog glGetShaderiv glGetString glGetUniformLocation
glLineWidth glLinkProgram glPixelStorei glReadPixels glRenderbufferStorage
glScissor glShaderSource glTexImage2D glTexParameterf glTexParameteri
glTexSubImage2D glUniform1fv glUniform1i glUniform1iv glUniform2fv glUniform2iv
glUniform3fv glUniform3iv glUniform4f glUniform4fv glUniform4iv
glUniformMatrix4fv glUseProgram glVertexAttrib1fv glVertexAttrib2fv
glVertexAttrib3fv glVertexAttrib4fv glVertexAttribDivisor glVertexAttribPointer
glViewport
""".split()

# OpenGL ES 3.0's own, past what the ES 2.0 loader declares.
ES3_SIGNATURES = {
    "glBindVertexArray": ("void", "GLuint array"),
    "glBlitFramebuffer": ("void", "GLint srcX0, GLint srcY0, GLint srcX1, GLint srcY1, "
                          "GLint dstX0, GLint dstY0, GLint dstX1, GLint dstY1, "
                          "GLbitfield mask, GLenum filter"),
    "glDeleteVertexArrays": ("void", "GLsizei n, const GLuint *arrays"),
    "glDrawArraysInstanced": ("void", "GLenum mode, GLint first, GLsizei count, GLsizei instancecount"),
    "glDrawBuffers": ("void", "GLsizei n, const GLenum *bufs"),
    "glDrawElementsInstanced": ("void", "GLenum mode, GLsizei count, GLenum type, "
                                "const void *indices, GLsizei instancecount"),
    "glGenVertexArrays": ("void", "GLsizei n, GLuint *arrays"),
    "glVertexAttribDivisor": ("void", "GLuint index, GLuint divisor"),
}

ES3_ENUMS = {
    "GL_COLOR_ATTACHMENT1": "0x8CE1", "GL_COLOR_ATTACHMENT2": "0x8CE2",
    "GL_COLOR_ATTACHMENT3": "0x8CE3", "GL_COLOR_ATTACHMENT4": "0x8CE4",
    "GL_COLOR_ATTACHMENT5": "0x8CE5", "GL_COLOR_ATTACHMENT6": "0x8CE6",
    "GL_COLOR_ATTACHMENT7": "0x8CE7", "GL_DEPTH_COMPONENT24": "0x81A6",
    "GL_DRAW_FRAMEBUFFER_BINDING": "0x8CA6", "GL_HALF_FLOAT": "0x140B",
    "GL_COMPRESSED_RGB8_ETC2": "0x9274", "GL_COMPRESSED_RGBA8_ETC2_EAC": "0x9278",
    "GL_DEPTH24_STENCIL8": "0x88F0", "GL_DEPTH_COMPONENT32F": "0x8CAC",
    "GL_DEPTH_STENCIL_ATTACHMENT": "0x821A", "GL_RGBA8": "0x8058",
    # Extensions WebGL exposes under the same numbers: ASTC and PVRTC.
    "GL_COMPRESSED_RGBA_ASTC_4x4_KHR": "0x93B0", "GL_COMPRESSED_RGBA_ASTC_8x8_KHR": "0x93B7",
    "GL_COMPRESSED_RGB_PVRTC_4BPPV1_IMG": "0x8C00", "GL_COMPRESSED_RGBA_PVRTC_4BPPV1_IMG": "0x8C02",
    # Named in rlgl's error and wrap tables and never answered by WebGL.
    "GL_MIRROR_CLAMP_EXT": "0x8742", "GL_STACK_OVERFLOW": "0x0503", "GL_STACK_UNDERFLOW": "0x0504",
}

ENUMS = """
GL_ARRAY_BUFFER GL_BACK GL_BLEND GL_CCW GL_CLAMP_TO_EDGE GL_COLOR_ATTACHMENT0
GL_COLOR_ATTACHMENT1 GL_COLOR_ATTACHMENT2 GL_COLOR_ATTACHMENT3 GL_COLOR_ATTACHMENT4
GL_COLOR_ATTACHMENT5 GL_COLOR_ATTACHMENT6 GL_COLOR_ATTACHMENT7 GL_COLOR_BUFFER_BIT
GL_COMPILE_STATUS GL_CULL_FACE GL_DEPTH_ATTACHMENT GL_DEPTH_BUFFER_BIT
GL_DEPTH_COMPONENT GL_DEPTH_COMPONENT16 GL_DEPTH_COMPONENT24 GL_DEPTH_COMPONENT24_OES
GL_DEPTH_COMPONENT32_OES GL_DEPTH_TEST GL_DRAW_FRAMEBUFFER_BINDING GL_DST_COLOR
GL_DYNAMIC_DRAW GL_ELEMENT_ARRAY_BUFFER GL_FALSE GL_FLOAT GL_FRAGMENT_SHADER
GL_FRAMEBUFFER GL_FRAMEBUFFER_ATTACHMENT_OBJECT_NAME
GL_FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE GL_FRAMEBUFFER_COMPLETE
GL_FRAMEBUFFER_INCOMPLETE_ATTACHMENT GL_FRAMEBUFFER_INCOMPLETE_DIMENSIONS
GL_FRAMEBUFFER_INCOMPLETE_MISSING_ATTACHMENT GL_FRAMEBUFFER_UNSUPPORTED GL_FRONT
GL_FUNC_ADD GL_FUNC_SUBTRACT GL_HALF_FLOAT GL_INFO_LOG_LENGTH GL_INVALID_ENUM
GL_INVALID_FRAMEBUFFER_OPERATION GL_INVALID_OPERATION GL_INVALID_VALUE GL_LEQUAL
GL_LINEAR GL_LINEAR_MIPMAP_LINEAR GL_LINK_STATUS GL_LUMINANCE GL_LUMINANCE_ALPHA
GL_MIRROR_CLAMP_EXT GL_NEAREST GL_NO_ERROR GL_ONE GL_ONE_MINUS_SRC_ALPHA
GL_OUT_OF_MEMORY GL_R16F_EXT GL_R32F_EXT GL_RED_EXT GL_RENDERBUFFER GL_RENDERER
GL_REPEAT GL_RGB GL_RGB16F_EXT GL_RGB32F_EXT GL_RGBA GL_RGBA16F_EXT GL_RGBA32F_EXT
GL_SCISSOR_TEST GL_SRC_ALPHA GL_STACK_OVERFLOW GL_STACK_UNDERFLOW GL_STATIC_DRAW
GL_STENCIL_ATTACHMENT GL_TEXTURE GL_TEXTURE0 GL_TEXTURE_2D GL_TEXTURE_CUBE_MAP
GL_TEXTURE_CUBE_MAP_POSITIVE_X GL_TEXTURE_MAG_FILTER GL_TEXTURE_MIN_FILTER
GL_TEXTURE_WRAP_S GL_TEXTURE_WRAP_T GL_TRIANGLES GL_TRIANGLE_STRIP GL_TRUE
GL_UNPACK_ALIGNMENT GL_UNSIGNED_BYTE GL_UNSIGNED_INT GL_UNSIGNED_SHORT
GL_UNSIGNED_SHORT_4_4_4_4 GL_UNSIGNED_SHORT_5_5_5_1 GL_UNSIGNED_SHORT_5_6_5 GL_VENDOR
GL_VERSION GL_VERTEX_SHADER
""".split()

HEAD = """// OpenGL ES 3.0 as a browser build imports it from the page.
//
// Generated by `runtime/browser/gengl.py`; edit that, not this. Each
// function is an import under the module `gl`, which `ferrits.js` answers
// over WebGL 2, and the enumerations are the ones rlgl reaches for.

#pragma once

#include <stddef.h>
#include <stdint.h>

typedef unsigned int GLenum;
typedef unsigned char GLboolean;
typedef unsigned int GLbitfield;
typedef signed char GLbyte;
typedef unsigned char GLubyte;
typedef short GLshort;
typedef unsigned short GLushort;
typedef int GLint;
typedef unsigned int GLuint;
typedef int GLsizei;
typedef float GLfloat;
typedef float GLclampf;
typedef char GLchar;
typedef intptr_t GLintptr;
typedef intptr_t GLsizeiptr;
typedef void GLvoid;
typedef int64_t GLint64;
typedef uint64_t GLuint64;
typedef unsigned short GLhalf;
typedef int GLfixed;

#define TS_GL_IMPORT(name) __attribute__((import_module("gl"), import_name(name)))

"""

TAIL = """
// The five strings rlgl asks for by name, whether or not this build's rlgl
// reached for every one of them.
#ifndef GL_VENDOR
#define GL_VENDOR 0x1F00
#endif
#ifndef GL_RENDERER
#define GL_RENDERER 0x1F01
#endif
#ifndef GL_VERSION
#define GL_VERSION 0x1F02
#endif
#ifndef GL_EXTENSIONS
#define GL_EXTENSIONS 0x1F03
#endif
#ifndef GL_SHADING_LANGUAGE_VERSION
#define GL_SHADING_LANGUAGE_VERSION 0x8B8C
#endif

// A pointer answered from the page has nowhere to point. The page copies the
// string into one of five buffers this side owns, one per name rlgl asks,
// and the pointer is to that.
TS_GL_IMPORT("getString") void tsi_gl_get_string(GLenum name, char *buf, GLsizei cap);

static inline const GLubyte *glGetString(GLenum name) {
  static char buf[5][1024];
  int slot = name == GL_VENDOR ? 0 : name == GL_RENDERER ? 1 : name == GL_VERSION ? 2
           : name == GL_SHADING_LANGUAGE_VERSION ? 3 : 4;
  tsi_gl_get_string(name, buf[slot], (GLsizei)sizeof buf[slot]);
  return (const GLubyte *)buf[slot];
}
"""


def main():
    glad = open(GLAD, encoding="utf-8", errors="replace").read()
    enums = {}
    for m in re.finditer(r"^#define (GL_[A-Z0-9_]+) (0x[0-9A-Fa-f]+|\d+)", glad, re.M):
        enums.setdefault(m.group(1), m.group(2))
    enums.update(ES3_ENUMS)
    sigs = {}
    for m in re.finditer(r"typedef (.+?) \(GLAD_API_PTR \*PFN(GL[A-Z0-9]+)PROC\)\((.*?)\);", glad):
        sigs[m.group(2)] = (m.group(1).strip(), m.group(3).strip())
    out = [HEAD]
    for name in ENUMS:
        value = enums.get(name)
        if value is None:
            raise SystemExit(f"{name} is in neither glad_gles2.h nor ES3_ENUMS")
        out.append(f"#define {name} {value}")
    out.append("")
    for fn in FUNCTIONS:
        if fn == "glGetString":
            continue
        sig = ES3_SIGNATURES.get(fn) or sigs.get(fn.upper())
        if sig is None:
            raise SystemExit(f"{fn} has no signature in glad_gles2.h and none written here")
        ret, params = sig
        params = params if params != "void" else ""
        out.append(f'TS_GL_IMPORT("{fn}") {ret} {fn}({params});')
    out.append(TAIL)
    with open(OUT, "w", encoding="utf-8") as f:
        f.write("\n".join(out))
    print(f"{len(FUNCTIONS)} functions and {len(ENUMS)} enumerations")


if __name__ == "__main__":
    main()
