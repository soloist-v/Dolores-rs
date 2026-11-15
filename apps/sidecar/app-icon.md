# Dolores app icon

`app-icon.png` is the canonical full-resolution RGBA artwork, generated with the
built-in imagegen tool. Preserve its transparent rounded corners.

## Design intent

Dolores draws philosophical inspiration from Westworld's hosts: autonomy,
judgment, and persistent pursuit of a goal within moral boundaries. The icon is
an original open labyrinth, not a reproduction of the show's imagery. A warm
central seed represents intent; the curved passages represent thought and choice;
a coral path extending outward represents choosing and pursuing one's own route.
Flat flowing forms and an ivory background keep the identity light and readable.

Run `npm run icons` from `apps/sidecar` to regenerate desktop and mobile icon
assets and the renderer icon. Browser extension builds reuse the generated PNGs.

## Generation prompt

```text
Use case: logo-brand. Design one beautiful premium app icon for DOLORES, an autonomous AI agent inspired philosophically by the hosts in Westworld: agency, awakening, choosing one's own path, persistent pursuit of a goal, with a moral compass. Create an ORIGINAL identity; do not reproduce any TV show's logo or maze.
Concept: AN OPEN LABYRINTH AT DAWN. A beautifully composed abstract circular labyrinth, with four generous sweeping curved bands that also suggest an iris or fingerprint, surrounds a small warm golden seed of intent. This is a lyrical emblem of consciousness choosing its way. One continuous coral-gold path begins by the center, curves gracefully through the openings and extends outward toward the upper right, ending in a clean tapered point. The labyrinth feels open and navigable, not confining. The outward gesture conveys purposeful independent action. Use thoughtful asymmetry, poised rhythmic curves and exquisitely balanced negative space. Give the curved bands subtle variations in length and termination to create an intriguing, coherent distinctive silhouette. No tiny maze micro-detail: four broad curves and one clearly legible path, visually rich yet readable at 24px.
Art direction: sophisticated flat vector-style graphic design with soft restrained color transitions. Main curved bands in luminous jade/teal and muted periwinkle; the independent path and central seed in warm coral, copper-apricot and soft gold. Colors are luminous and refined with enough contrast, never navy or near black. Precise smooth curves, elegant tapered ends, no bulky square modules. No 3D, no bevel, no extrusion, no plastic, no metallic surface, no cast shadows, no glossy highlights, no sparkle effects. Mature, poetic, intentional, not a toy or generic technology badge.
Composition: optically centered emblem occupies 72 percent of a warm ivory rounded-square tile with generous margins. Square image, front-facing. Rounded tile inset 3 percent from all canvas edges; genuinely transparent outside it, smooth clean alpha edges, absolutely no outside speckles. No exterior shadow, no lettering or D monogram, no captions, no mockup, no layout sheet, no robot face, no literal eyeball, no brain, no gears, no arrows attached as separate UI symbols. One finished production application icon.
```
