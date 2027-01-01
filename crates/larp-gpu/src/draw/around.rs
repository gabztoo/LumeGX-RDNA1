//! What the layer does of its own around a dispatch of the title's: passes ahead of it and behind it, and what it notes of the
//! views it binds. The same whichever way the dispatch goes to the host list ([`super::native`] or [`State::bind`]).

use super::*;

impl State {
    /// Behind the bind of a dispatch of `p`: what is noted of the views it binds.
    pub(super) fn note_bound(&self, p: &HostPipeline) {
        self.note_hair(p);
        // What our pass takes from the probes' activation (`crate::screenprobes`).
        if let Some(stage) = p.stages.first()
            && crate::screenprobes::watched(&stage.shader.hash)
        {
            crate::screenprobes::noted(&stage.shader.hash, &self.shared_too(p, stage));
        }
    }

    /// Ahead of an indirect dispatch of `p`, before it is bound.
    pub(super) fn ahead_of_indirect(&mut self, list: &HostList, p: &HostPipeline) {
        // The rooms of the title's world probes while a mirror is in view (`crate::screenprobes::mirrorroom`, LARP_MIRROR_ROOM).
        if crate::screenprobes::mirrorroom::on()
            && p.stages.first().is_some_and(|s| crate::screenprobes::mirrorroom::before(&s.shader.hash))
        {
            let views = self.table_views(p, true);
            crate::screenprobes::mirrorroom::rooms(list, self, &views);
        }
        // The cells' rooms: what our hits say of them first (`crate::swrtfill`).
        if crate::swrtfill::on() && crate::screenprobes::title::in_use() && p.stages.first().is_some_and(|s| s.shader.hash == crate::swrtfill::ROOMS) {
            let views = self.table_views(p, true);
            crate::screenprobes::bounce::rooms(list, self, &views);
        }
        // The same for its world probes (`crate::swrtworld`), and where they lie as it filters them.
        if crate::swrtworld::on()
            && crate::screenprobes::world::goes_on()
            && let Some(stage) = p.stages.first()
        {
            if stage.shader.hash == crate::swrtworld::ROOMS {
                let views = self.table_views(p, true);
                crate::screenprobes::world::rooms(list, self, &views);
            } else if stage.shader.hash == crate::swrtworld::FILTER {
                crate::screenprobes::world::noted(&self.table_views(p, true));
            }
        }
    }

    /// Behind a dispatch of `p`. `args`: where the arguments of an indirect one lie. `resolves`: [`State::light_put_back`] said so.
    pub(super) fn behind_dispatch(&mut self, list: &HostList, p: &HostPipeline, resolves: bool, args: Option<(&ID3D12Resource, u64)>) {
        crate::ambient::dispatched(list, self, p);
        // What the camera sees while a mirror is in view (`crate::screenprobes::mirrorroom`, LARP_MIRROR_ROOM).
        if crate::screenprobes::mirrorroom::on()
            && let Some(stage) = p.stages.first()
            && crate::screenprobes::mirrorroom::pictures(&stage.shader.hash)
        {
            let views = self.table_views(p, true);
            crate::screenprobes::mirrorroom::camera(list, self, &views);
        }
        if let Some(args) = args {
            // Its world probes' rays and light while a mirror is in view (`crate::screenprobes::mirrorroom`, LARP_MIRROR_ROOM).
            if crate::screenprobes::mirrorroom::on()
                && let Some(stage) = p.stages.first()
                && crate::screenprobes::mirrorroom::after(&stage.shader.hash)
            {
                let views = self.table_views(p, true);
                crate::screenprobes::mirrorroom::dispatched(list, self, &stage.shader.hash, &views, args);
            }
            // The light of the title's cache: ours by the same program comes later in this list (`LARP_SWRT_LIGHT=title`).
            if crate::swrttitle::on() && !crate::screenprobes::simple_lit() && p.stages.first().is_some_and(|s| s.shader.hash == crate::swrttitle::SHADE) {
                self.shade_noted();
                if crate::swrttitle::summed() {
                    crate::screenprobes::titlelamps::look(list, &self.table_views(p, true));
                }
            }
            // The cache's rays: ours over them (`crate::swrtfill`).
            let ours = crate::swrttitle::on() && crate::screenprobes::title::in_use();
            if ours && crate::swrtfill::on() && p.stages.first().is_some_and(|s| crate::swrtfill::GATHER.contains(&s.shader.hash.as_str())) {
                let views = self.table_views(p, true);
                crate::screenprobes::bounce::gathered(list, self, &views, args);
            }
            // Its cells' rays to the sun: ours over them (`crate::swrtsun`).
            if ours && crate::swrtsun::on() && p.stages.first().is_some_and(|s| crate::swrtsun::TRACE.contains(&s.shader.hash.as_str())) {
                let views = self.table_views(p, true);
                let count = self.user_value(true, 2, RootType::Constants, 0);
                crate::screenprobes::sun::traced(list, self, &views, args, count);
            }
            // Its world probes' rays: ours over them (`crate::swrtworld`).
            if crate::swrttitle::on() && crate::screenprobes::world::goes_on() && crate::swrtworld::on() && p.stages.first().is_some_and(|s| crate::swrtworld::GATHER.contains(&s.shader.hash.as_str())) {
                let views = self.table_views(p, true);
                crate::screenprobes::world::gathered(list, self, &views, args);
            }
            // What light the cells filled have come to, for the log.
            if ours && crate::swrtfill::on() && crate::screenprobes::bounce::sums() && p.stages.first().is_some_and(|s| s.shader.hash == crate::swrtfill::HARMONICS) {
                let views = self.table_views(p, true);
                crate::screenprobes::bounce::summed(list, self, &views);
            }
        }
        // The adaptive emitters' W from our light store (`crate::screenprobes`, LARP_PROBE_WORLD_CACHE), before the
        // light score reads them.
        if let Some(stage) = p.stages.first()
            && crate::screenprobes::cache_emitters_wanted(&stage.shader.hash)
            && crate::screenprobes::cache_emitters(list, &self.table_views(p, true))
        {
            self.after_foreign(list);
        }
        // Uncovered ground's light history, behind the screen probes' resolve (`LARP_PROBE_HISTORY_FILL`).
        if let Some(stage) = p.stages.first()
            && crate::screenprobes::history_fill_after(&stage.shader.hash)
            && crate::screenprobes::history_fill_dispatched(list, &self.table_views(p, true))
        {
            self.after_foreign(list);
        }
        // The shade of vehicles and people in that light, for the picture alone (`LARP_BODY_SHADE`).
        if resolves
            && let Some(stage) = p.stages.first()
            && crate::screenprobes::body_shade_dispatched(list, &self.shared_too(p, stage))
        {
            self.after_foreign(list);
        }
        // The picture's light for the probes, where the title's own upscaler runs (`crate::screenprobes`).
        if args.is_none()
            && let Some(stage) = p.stages.first()
            && crate::screenprobes::own_upscaler(&stage.shader.hash)
        {
            let views = self.table_views(p, true);
            crate::screenprobes::own_upscaled(list, self, &views);
        }
        // The light score's read of what the dispatch wrote (`LARP_LIGHT_SCORE`).
        if let Some(stage) = p.stages.first()
            && crate::screenprobes::score_after(&stage.shader.hash)
            && crate::screenprobes::score_dispatched(list, &stage.shader.hash, &self.table_views(p, true))
        {
            self.after_foreign(list);
        }
    }
}
