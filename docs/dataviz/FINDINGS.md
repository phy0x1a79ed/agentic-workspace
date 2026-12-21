# What Tony's past corrections say

A reading of Tony's messages in about 25 sessions, 2026-09 to 2026-12. This is evidence for the interview. Tony has not confirmed any of it as a rule. The extracted messages are on mizar in `~/.local/state/awm/dataviz-evidence/`, outside the repo because they are private: `miz.txt` and `alt.txt` hold recent sessions, `fig.txt` holds the archived figure sessions.

## Choosing the form

- Growth forms: Tony asked for stacked bars, raised overlap and suggested I-beams, then asked for nested intervals that go down the hierarchy. He later chose to keep continuous bars.
- Three sets that overlap: a 3-way Venn diagram.
- A distribution per group: a split violin (left) and box (right). Used for fosmid read quality and the Metasmith reproduction figure.
- Many items with one count each: bars ranked from most to least, with no x labels (fosmid barcode pairs).
- Several measures over one x: stacked subplots that share the x axis.
- Flow through filters: a Sankey, with the column names aligned.
- Replicates that should group: a dendrogram whose branch height is the distance.
- Removed: a heatmap that "just looks like noise".
- A 2-y-axis plot was considered once. Subplots were used in later requests.

## Style

- Text: no descriptions, few subtitles, no repeated words in labels ("Purify samples" becomes "Purify").
- Axes: share them, drop inner ticks and labels, often drop gridlines. Use a `k` suffix for thousands.
- Space: halve heights, tighten gaps, widen boxes. Put more gap between groups than inside them.
- Legends: stack them vertically and align them. Use a bar that spans the entries a label covers.
- Colour: it follows the entity. Spirulina is green. EPI300 and PCC1 are cool, clones 1 and 2 are hot. Workflow figures use Plotly 636EFA, 00CC96, EF553B and AB63FA, or are monochrome.
- Case: sentence case, except proper names and tool names (CarveMe, CheckV).
- Honesty: the same quantity has the same length everywhere. Show unmatched or missing data instead of hiding it.
- Pages: one card per section, a light/dark toggle, SVG download.
- Tony named artifact 779a5f92 "a finished figure" that "should set the basis for theme" (2026-10-04).

## Depends on context

- Font: Quicksand on the fosmid page, Arial in the manuscript.
- Log axes: asked for on reads and citations, refused on read length and contaminant counts.

## Existing pieces

- Claude Code ships a `dataviz` skill with a colour validator. Its name collides with the entry phrase "use dataviz". Its palette appears to change between versions.
- metasmith has a Plotly template at `src/metasmith_libraries/resources/lib/local/figures`: Arial 16, black axes, no grid. Two scripts import it.
- The awm deploy copies only `SKILL.md` for each skill, not its other files (`scripts/awm-deploy.sh`).
