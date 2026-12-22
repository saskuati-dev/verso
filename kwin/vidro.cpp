/*
    Vidro do verso: desfoca de leve o que está atrás da janela do verso e o
    entorta perto da borda, como uma lente. Não toca em nenhuma outra janela.

    A captura do fundo e o desfoque (dual Kawase) seguem o efeito Blur do KWin.

    SPDX-FileCopyrightText: 2010 Fredrik Höglund <fredrik@kde.org>
    SPDX-FileCopyrightText: 2018 Alex Nemeth <alex.nemeth329@gmail.com>
    SPDX-FileCopyrightText: 2026 saskuati-dev
    SPDX-License-Identifier: GPL-2.0-or-later
*/
#include <effect/effect.h>
#include <effect/effecthandler.h>
#include <effect/effectwindow.h>
#include <core/rendertarget.h>
#include <core/renderviewport.h>
#include <opengl/eglcontext.h>
#include <opengl/glframebuffer.h>
#include <opengl/glshader.h>
#include <opengl/glshadermanager.h>
#include <opengl/gltexture.h>
#include <opengl/glvertexbuffer.h>
#include <scene/backgroundeffectitem.h>
#include <scene/windowitem.h>
#include <wayland/surface.h>

#include <QMatrix4x4>
#include <array>
#include <unordered_map>

using namespace KWin;

namespace
{
// Largura da borda curva e o quanto ela puxa a imagem para dentro.
constexpr float BEVEL = 24;
constexpr float PULL = 46;
constexpr float BLUR = 1.6;
constexpr int LEVELS = 3;
// Até onde uma mudança atrás da janela altera o que se vê.
constexpr int REACH = 60;

const QByteArray VERTEX = R"(#version 140
uniform mat4 mvp;
in vec2 position;
in vec2 texcoord;
out vec2 uv;
out vec2 at;
void main() {
    gl_Position = mvp * vec4(position, 0.0, 1.0);
    uv = texcoord;
    at = position;
}
)";

const QByteArray DOWN = R"(#version 140
uniform sampler2D tex;
uniform vec2 px;
in vec2 uv;
out vec4 color;
void main() {
    color = (texture(tex, uv) * 4.0
        + texture(tex, uv - px) + texture(tex, uv + px)
        + texture(tex, uv + vec2(px.x, -px.y)) + texture(tex, uv - vec2(px.x, -px.y))) / 8.0;
}
)";

const QByteArray UP = R"(
vec4 smooth_at(vec2 p) {
    return (texture(tex, p + vec2(-px.x * 2.0, 0.0)) + texture(tex, p + vec2(px.x * 2.0, 0.0))
        + texture(tex, p + vec2(0.0, px.y * 2.0)) + texture(tex, p + vec2(0.0, -px.y * 2.0))
        + (texture(tex, p + vec2(-px.x, px.y)) + texture(tex, p + px)
        + texture(tex, p + vec2(px.x, -px.y)) + texture(tex, p - px)) * 2.0) / 12.0;
}
)";

const QByteArray HEAD = R"(#version 140
uniform sampler2D tex;
uniform vec2 px;
in vec2 uv;
in vec2 at;
out vec4 color;
)";

const QByteArray UPSAMPLE = HEAD + UP + "void main() { color = smooth_at(uv); }\n";

// Uma placa com a borda abaulada: quanto mais perto da beirada, mais inclinada a
// superfície e mais para dentro ela mostra. O vermelho e o azul desviam
// diferente, o que dá a leve franja de cor do vidro.
const QByteArray LENS = HEAD + UP + R"(
uniform sampler2D sharp;
uniform vec2 size;
uniform float radius;
uniform float bevel;
uniform float pull;
uniform float opacity;
void main() {
    vec2 half_size = size * 0.5;
    vec2 p = at - half_size;
    float r = min(radius, min(half_size.x, half_size.y));
    vec2 q = abs(p) - half_size + r;
    float edge = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
    // Direção suave: gira aos poucos entre os lados, sem vinco na diagonal.
    vec2 w = max(q + bevel, 0.0);
    vec2 normal = sign(p) * w * w / max(length(w * w), 0.001);
    float t = clamp(1.0 + edge / bevel, 0.0, 1.0);
    float slope = 1.0 - sqrt(1.0 - t * t * 0.98);
    vec2 shift = normal * slope * pull / size * vec2(-1.0, 1.0);
    vec2 red = uv + shift * 0.92;
    vec2 green = uv + shift;
    vec2 blue = uv + shift * 1.08;
    vec3 soft = vec3(smooth_at(red).r, smooth_at(green).g, smooth_at(blue).b);
    vec3 crisp = vec3(texture(sharp, red).r, texture(sharp, green).g, texture(sharp, blue).b);
    // Na beirada a imagem fica mais nítida, senão a curva não se percebe.
    color = vec4(mix(soft, crisp, smoothstep(0.15, 0.75, t) * 0.75), 1.0);
    float luma = dot(color.rgb, vec3(0.2126, 0.7152, 0.0722));
    color.rgb = clamp(mix(vec3(luma), color.rgb, 1.25), 0.0, 1.0);
    // Fundo claro escurece um pouco, para a letra branca continuar legível.
    color.rgb *= mix(1.0, 0.62, smoothstep(0.35, 0.95, dot(soft, vec3(0.2126, 0.7152, 0.0722))));
    color *= opacity * (1.0 - smoothstep(-0.5, 0.5, edge));
}
)";
}

class VersoVidro : public Effect
{
    Q_OBJECT

    struct Frames
    {
        std::array<std::unique_ptr<GLTexture>, LEVELS> textures;
        std::array<std::unique_ptr<GLFramebuffer>, LEVELS> buffers;
    };

    struct Pane
    {
        std::unordered_map<RenderView *, Frames> frames;
        std::unique_ptr<BackgroundEffectItem> item;
        float radius = 0;
    };

public:
    VersoVidro()
    {
        auto make = [](const QByteArray &fragment) {
            return ShaderManager::instance()->generateCustomShader(ShaderTrait::MapTexture, VERTEX, fragment);
        };
        m_down = make(DOWN);
        m_up = make(UPSAMPLE);
        m_lens = make(LENS);
        m_valid = m_down && m_up && m_lens;
        if (!m_valid) {
            qWarning("verso_vidro: o shader não compilou; efeito desligado");
            return;
        }
        connect(effects, &EffectsHandler::windowAdded, this, &VersoVidro::add);
        connect(effects, &EffectsHandler::windowDeleted, this, [this](EffectWindow *w) {
            if (auto it = m_watched.find(w); it != m_watched.end()) {
                disconnect(it->second);
                m_watched.erase(it);
            }
            if (m_panes.contains(w)) {
                effects->makeOpenGLContextCurrent();
                m_panes.erase(w);
            }
        });
        connect(effects, &EffectsHandler::viewRemoved, this, [this](RenderView *view) {
            effects->makeOpenGLContextCurrent();
            for (auto &[w, pane] : m_panes) {
                pane.frames.erase(view);
            }
        });
        for (EffectWindow *w : effects->stackingOrder()) {
            add(w);
        }
    }

    ~VersoVidro() override
    {
        effects->makeOpenGLContextCurrent();
        m_panes.clear();
        m_down.reset();
        m_up.reset();
        m_lens.reset();
    }

    static bool supported()
    {
        return effects->isOpenGLCompositing();
    }

    bool isActive() const override
    {
        return m_valid && !m_panes.empty() && !effects->isScreenLocked();
    }

    int requestedEffectChainPosition() const override
    {
        return 21; // logo depois do Blur
    }

    bool blocksDirectScanout() const override
    {
        return false;
    }

    void prePaintScreen(ScreenPrePaintData &data) override
    {
        m_view = data.view;
        effects->prePaintScreen(data);
    }

    bool drawWindow(const RenderTarget &target, const RenderViewport &viewport, EffectWindow *w, int mask, const Region &region, WindowPaintData &data) override
    {
        if (auto it = m_panes.find(w); it != m_panes.end()) {
            refract(target, viewport, w, it->second, region, data);
        }
        return effects->drawWindow(target, viewport, w, mask, region, data);
    }

private:
    /// O verso pede vidro com um desfoque de lado r colado por fora do canto da
    /// janela, (-r, -r, r, r): o efeito Blur não desenha nada ali, e r é o raio.
    static int wanted(EffectWindow *w)
    {
        const auto surface = w->surface();
        if (!surface || surface->blurRegion().isEmpty()) {
            return 0;
        }
        const RectF r = surface->blurRegion().boundingRect();
        return r.right() == 0 && r.bottom() == 0 && r.width() == r.height() ? int(r.width()) : 0;
    }

    void add(EffectWindow *w)
    {
        if (!w->surface()) {
            return;
        }
        // Presa ao efeito, e não à janela: descarregado, ele não pode ser chamado.
        m_watched[w] = connect(w->surface(), &SurfaceInterface::blurChanged, this, [this, w] {
            check(w);
        });
        connect(w, &EffectWindow::windowFrameGeometryChanged, this, &VersoVidro::check);
        check(w);
    }

    void check(EffectWindow *w)
    {
        const int radius = w->isDeleted() ? 0 : wanted(w);
        auto it = m_panes.find(w);
        if (radius <= 0) {
            if (it != m_panes.end()) {
                effects->makeOpenGLContextCurrent();
                m_panes.erase(it);
            }
            return;
        }
        Pane &pane = m_panes[w];
        if (!pane.item) {
            pane.item = std::make_unique<BackgroundEffectItem>(w->windowItem());
            pane.item->setPixelsToExpandRepaintsBelowOpaqueRegions(REACH);
            w->addRepaintFull();
        }
        pane.radius = radius;
        pane.item->setEffectBoundingRect(RectF(QPointF(0, 0), w->size()));
    }

    bool prepare(Frames &f, const QSize &size, GLenum format)
    {
        if (f.textures[0] && f.textures[0]->size() == size && f.textures[0]->internalFormat() == format) {
            return true;
        }
        f = {};
        for (int i = 0; i < LEVELS; ++i) {
            auto texture = GLTexture::allocate(format, (size / (1 << i)).expandedTo(QSize(1, 1)));
            if (!texture) {
                f = {};
                return false;
            }
            texture->setFilter(GL_LINEAR);
            texture->setWrapMode(GL_CLAMP_TO_EDGE);
            auto buffer = std::make_unique<GLFramebuffer>(texture.get());
            if (!buffer->valid()) {
                f = {};
                return false;
            }
            GLFramebuffer::pushFramebuffer(buffer.get());
            glClearColor(0, 0, 0, 0);
            glClear(GL_COLOR_BUFFER_BIT);
            GLFramebuffer::popFramebuffer();
            f.textures[i] = std::move(texture);
            f.buffers[i] = std::move(buffer);
        }
        return true;
    }

    static void quad(std::span<GLVertex2D> &out, const RectF &r, const QSizeF &whole)
    {
        const float x0 = r.left(), y0 = r.top(), x1 = r.right(), y1 = r.bottom();
        auto vertex = [&](float x, float y) {
            return GLVertex2D{.position = QVector2D(x, y), .texcoord = QVector2D(x / whole.width(), 1.0 - y / whole.height())};
        };
        const GLVertex2D v[] = {vertex(x0, y0), vertex(x1, y1), vertex(x0, y1), vertex(x0, y0), vertex(x1, y0), vertex(x1, y1)};
        std::ranges::copy(v, out.begin());
        out = out.subspan(6);
    }

    static QVector2D stepOf(const GLTexture *t)
    {
        return QVector2D(0.5 * BLUR / t->width(), 0.5 * BLUR / t->height());
    }

    void refract(const RenderTarget &target, const RenderViewport &viewport, EffectWindow *w, Pane &pane, const Region &region, const WindowPaintData &data)
    {
        const RectF frame(w->x() + data.xTranslation(), w->y() + data.yTranslation(), w->width() * data.xScale(), w->height() * data.yScale());
        const Rect box = frame.rounded();
        if (box.isEmpty()) {
            return;
        }
        const Rect device = viewport.mapToDeviceCoordinates(box).rounded();
        const Rect scaled = box.scaled(viewport.scale()).rounded();

        QList<RectF> shape;
        const RectF whole(0, 0, scaled.width(), scaled.height());
        if (region == Region::infinite()) {
            shape.append(whole);
        } else {
            for (const Rect &r : region.rects()) {
                if (const RectF cut = RectF(r.translated(-device.topLeft())).intersected(whole); !cut.isEmpty()) {
                    shape.append(cut);
                }
            }
        }
        Frames &f = pane.frames[m_view];
        if (shape.isEmpty() || !prepare(f, box.size(), target.texture() ? target.texture()->internalFormat() : GL_RGBA8)) {
            return;
        }

        // O que está atrás, guardado entre quadros: só o que mudou é copiado.
        const Region dirty = viewport.mapFromDeviceCoordinatesContained(region) & box;
        for (const Rect &r : dirty.rects()) {
            f.buffers[0]->blitFromRenderTarget(target, viewport, r, r.translated(-box.topLeft()));
        }

        GLVertexBuffer *vbo = GLVertexBuffer::streamingBuffer();
        vbo->reset();
        vbo->setAttribLayout(std::span(GLVertexBuffer::GLVertex2DLayout), sizeof(GLVertex2D));
        const int count = shape.size() * 6;
        auto map = vbo->map<GLVertex2D>(6 + count);
        if (!map) {
            return;
        }
        std::span<GLVertex2D> out = *map;
        quad(out, RectF(0, 0, box.width(), box.height()), box.size());
        for (const RectF &r : shape) {
            quad(out, r, scaled.size());
        }
        vbo->unmap();
        vbo->bindArrays();

        QMatrix4x4 flat;
        flat.ortho(QRectF(0, 0, box.width(), box.height()));
        auto pass = [&](GLShader *shader, int from, int to) {
            ShaderManager::instance()->pushShader(shader);
            shader->setUniform("mvp", flat);
            shader->setUniform("px", stepOf(f.textures[from].get()));
            f.textures[from]->bind();
            GLFramebuffer::pushFramebuffer(f.buffers[to].get());
            vbo->draw(GL_TRIANGLES, 0, 6);
            GLFramebuffer::popFramebuffer();
            ShaderManager::instance()->popShader();
        };
        for (int i = 1; i < LEVELS; ++i) {
            pass(m_down.get(), i - 1, i);
        }
        for (int i = LEVELS - 1; i > 1; --i) {
            pass(m_up.get(), i, i - 1);
        }

        const float scale = viewport.scale();
        QMatrix4x4 screen = viewport.projectionMatrix();
        screen.translate(scaled.x(), scaled.y());
        ShaderManager::instance()->pushShader(m_lens.get());
        m_lens->setUniform("mvp", screen);
        m_lens->setUniform("px", stepOf(f.textures[1].get()));
        m_lens->setUniform("size", QVector2D(scaled.width(), scaled.height()));
        m_lens->setUniform("radius", pane.radius * scale);
        m_lens->setUniform("bevel", BEVEL * scale);
        m_lens->setUniform("pull", PULL * scale);
        m_lens->setUniform("opacity", float(w->opacity() * data.opacity()));
        m_lens->setUniform("sharp", 1);
        glActiveTexture(GL_TEXTURE1);
        f.textures[0]->bind();
        glActiveTexture(GL_TEXTURE0);
        f.textures[1]->bind();
        glEnable(GL_BLEND);
        glBlendFunc(GL_ONE, GL_ONE_MINUS_SRC_ALPHA);
        vbo->draw(GL_TRIANGLES, 6, count);
        glDisable(GL_BLEND);
        ShaderManager::instance()->popShader();
        vbo->unbindArrays();
        glActiveTexture(GL_TEXTURE1);
        f.textures[0]->unbind();
        glActiveTexture(GL_TEXTURE0);
        f.textures[1]->unbind();
    }

    std::unique_ptr<GLShader> m_down, m_up, m_lens;
    std::unordered_map<EffectWindow *, Pane> m_panes;
    std::unordered_map<EffectWindow *, QMetaObject::Connection> m_watched;
    RenderView *m_view = nullptr;
    bool m_valid = false;
};

KWIN_EFFECT_FACTORY_SUPPORTED(VersoVidro, "metadata.json", return VersoVidro::supported();)

#include "vidro.moc"
