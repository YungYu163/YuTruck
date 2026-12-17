# Map preparation speed (GPL-3.0-or-later)

## Bottleneck found
Map builds default to half the processor threads and the Windows allocator.
The existing "Prepare Maps Faster" mode (`MapSettings.fast`) already
implements full parallelism: every thread, more blocks drawn at once while
memory has room (`threads::Effort::full`, capped at four fifths of RAM),
and the mimalloc allocator in the builder process ("twice as fast" per
`crates/setup/src/map_builder.rs`). It was off by default.

## Change
- `crates/host/src/settings.rs`: `MapSettings::default().fast` false -> true.
  New installs prepare maps at full speed. Existing settings files keep
  their stored value; toggle "Prepare maps faster" on the Map page if off.

## Safety
No map output change: thread count and allocator do not change results
(`threads.rs`: "How the work is shared doesn't change the map").
Memory guard unchanged: extra blocks only while free memory stays above
the reserve; past four fifths of RAM it falls back to the normal budget.

## Not done
No new caching/parallel code: the pipeline is already parallel
(`threads::in_order_telling`); remaining time is inherent sector/tile work.
Skipping buildings/roads layers is available in settings if wanted.

LICENSE unchanged (GPL v3). Not built/tested on Windows here.
