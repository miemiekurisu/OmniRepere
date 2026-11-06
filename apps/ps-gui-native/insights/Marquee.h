#pragma once

// The horizontal reveal for a row whose name or folder does not fit.
//
// Competitors solve this the same way: the selected row scrolls its text band once, rests long
// enough to read the tail, snaps back, and repeats.  The arithmetic lives here rather than in the
// window so the timing can be driven without a dispatcher, a window or a clock -- LogicProbe owns
// every boundary below.
//
// Shape: hold at the start (the beginning is readable without motion), scroll until the tail is
// flush with the right edge, hold at the tail, snap back, repeat.  The snap is deliberate: a
// reverse animation costs a second traverse and reads as an unrelated gesture.
//
// Speed is derived from the distance so a very long path still finishes a cycle in a bounded time.
// The two clamps keep it readable on short overflows and prevent a pathological distance from
// turning the row into a strobe.
#include <algorithm>
#include <cmath>
#include <cstdint>

namespace omni::insights
{
    struct MarqueeTiming
    {
        // 30 fps.  A row is one translate per tick; there is nothing here worth 60 Hz, and the
        // window's own painted frames are what the eye follows.
        int tickMs = 33;
        // The beginning is legible the moment the row is selected, so this is a beat rather than a
        // pause; it also keeps a streamed answer that re-renders the same row from restarting mid-
        // scroll in a way the eye notices.
        int startHoldMs = 700;
        // The tail is the only part of a long path nobody can otherwise read.
        int tailHoldMs = 2000;
        double minimumPixelsPerSecond = 48.0;
        double maximumPixelsPerSecond = 260.0;
        // A full traverse aims for this duration and the clamps above decide the rest.
        int preferredTraverseMs = 3200;
        // Below one pixel of overflow there is nothing to reveal, and starting the timer would be
        // pure cost.
        double minimumDistancePx = 1.0;
    };

    enum class MarqueePhase
    {
        Idle,
        StartHold,
        Scroll,
        TailHold,
    };

    // The largest distance the state machine will accept.  A bogus viewport or a corrupt measure
    // must not turn into a multi-hour cycle; 100,000 dp is far beyond any real row.
    inline constexpr double MaxMarqueeDistancePx = 100000.0;
    // A UI thread that was blocked for a second or more must not replay a whole scroll in one tick.
    inline constexpr int MaxMarqueeAdvanceMs = 1000;

    class Marquee
    {
    public:
        explicit Marquee(MarqueeTiming timing = MarqueeTiming{}) : timing_{ timing } {}

        MarqueeTiming const& Timing() const noexcept { return timing_; }

        // Starts a fresh cycle for this overflow distance.  Returns false and stays Idle when there
        // is nothing worth animating, which is also the answer for a non-finite distance.
        bool Start(double distancePx)
        {
            if (!std::isfinite(distancePx) || distancePx < timing_.minimumDistancePx) {
                Stop();
                return false;
            }
            distancePx_ = std::min(distancePx, MaxMarqueeDistancePx);
            offsetPx_ = 0.0;
            const double traverseMs = static_cast<double>(
                std::max(timing_.preferredTraverseMs, 1));
            // Both bounds are ordered before use: std::clamp has undefined behaviour when its
            // lower bound is above its upper one, and a timing struct that came from a future
            // config path must not be able to turn a row into a strobe or a no-op.
            const double minimumSpeed = std::max(timing_.minimumPixelsPerSecond, 0.0);
            const double maximumSpeed = std::max(timing_.maximumPixelsPerSecond, minimumSpeed);
            double speed = distancePx_ * 1000.0 / traverseMs;
            speed = std::min(std::max(speed, minimumSpeed), maximumSpeed);
            if (!(speed > 0.0) || !std::isfinite(speed)) {
                Stop();
                return false;
            }
            pixelsPerMs_ = speed / 1000.0;
            startHoldRemainingMs_ = std::max(timing_.startHoldMs, 0);
            tailHoldRemainingMs_ = 0;
            phase_ = startHoldRemainingMs_ > 0 ? MarqueePhase::StartHold : MarqueePhase::Scroll;
            return true;
        }

        void Stop() noexcept
        {
            phase_ = MarqueePhase::Idle;
            distancePx_ = 0.0;
            offsetPx_ = 0.0;
            pixelsPerMs_ = 0.0;
            startHoldRemainingMs_ = 0;
            tailHoldRemainingMs_ = 0;
        }

        bool Running() const noexcept { return phase_ != MarqueePhase::Idle; }
        MarqueePhase Phase() const noexcept { return phase_; }
        double DistancePx() const noexcept { return distancePx_; }
        double OffsetPx() const noexcept { return offsetPx_; }

        // Consumes elapsed time.  A negative or zero reading leaves the cycle untouched, because a
        // clock that went backwards proves nothing about how much of the hold has passed.
        void Advance(int elapsedMs) noexcept
        {
            if (phase_ == MarqueePhase::Idle || elapsedMs <= 0) {
                return;
            }
            std::int64_t remaining = std::min<std::int64_t>(elapsedMs, MaxMarqueeAdvanceMs);
            // Four phases and every iteration either consumes time or leaves the phase it was in,
            // so this bound is unreachable; it exists so a future edit cannot create a spin.
            for (int guard = 0; guard < 8 && remaining > 0 && phase_ != MarqueePhase::Idle;
                 ++guard) {
                switch (phase_) {
                case MarqueePhase::StartHold: {
                    const std::int64_t used = std::min<std::int64_t>(
                        remaining, startHoldRemainingMs_);
                    startHoldRemainingMs_ -= used;
                    remaining -= used;
                    if (startHoldRemainingMs_ <= 0) {
                        phase_ = MarqueePhase::Scroll;
                    }
                    break;
                }
                case MarqueePhase::Scroll: {
                    const double left = distancePx_ - offsetPx_;
                    if (pixelsPerMs_ <= 0.0 || left <= 0.0) {
                        phase_ = MarqueePhase::TailHold;
                        tailHoldRemainingMs_ = std::max(timing_.tailHoldMs, 0);
                        break;
                    }
                    const std::int64_t needed = static_cast<std::int64_t>(std::ceil(left / pixelsPerMs_));
                    const std::int64_t used = std::min<std::int64_t>(remaining,
                        std::max<std::int64_t>(needed, 1));
                    offsetPx_ = std::min(distancePx_,
                        offsetPx_ + pixelsPerMs_ * static_cast<double>(used));
                    remaining -= used;
                    if (offsetPx_ >= distancePx_) {
                        offsetPx_ = distancePx_;
                        phase_ = MarqueePhase::TailHold;
                        tailHoldRemainingMs_ = std::max(timing_.tailHoldMs, 0);
                    }
                    break;
                }
                case MarqueePhase::TailHold: {
                    const std::int64_t used = std::min<std::int64_t>(
                        remaining, tailHoldRemainingMs_);
                    tailHoldRemainingMs_ -= used;
                    remaining -= used;
                    if (tailHoldRemainingMs_ <= 0) {
                        // Snap back.  The next start hold begins at the origin, so a cycle that
                        // outlives its selection change never leaves a row half scrolled.
                        offsetPx_ = 0.0;
                        startHoldRemainingMs_ = std::max(timing_.startHoldMs, 0);
                        phase_ = startHoldRemainingMs_ > 0 ? MarqueePhase::StartHold
                                                           : MarqueePhase::Scroll;
                    }
                    break;
                }
                case MarqueePhase::Idle:
                    break;
                }
            }
        }

    private:
        MarqueeTiming timing_{};
        MarqueePhase phase_ = MarqueePhase::Idle;
        double distancePx_ = 0.0;
        double offsetPx_ = 0.0;
        double pixelsPerMs_ = 0.0;
        std::int64_t startHoldRemainingMs_ = 0;
        std::int64_t tailHoldRemainingMs_ = 0;
    };
}
