# Data visualization decisions

## flow (2026-12-20)

**Question.** What happens between "here is a table" and the first figure?

**Tony's words.** "ideally, there should be stages: identify visualization -> implement according to style template. if agent can not do step 1, they can ask. this should enable autonomy and can be tuned over time."

**Design.**

1. **Identify the visualization.** The agent works out the chart type from the data and the request. It asks Tony only when it cannot decide.
2. **Implement it** from the style template.

- The entry is a plain request, such as "use dataviz to draw out the x data".
- The request may name the form, such as "... as a UMAP". Stage 1 then takes the named form.
- The skill is tuned over time, so that a request needs less and less specification.
- The agent's earlier proposal, up to three questions and then several candidate charts, is not the design.

**Landed.** Nothing built yet.
