# AGENTS.md — docs

Project documentation and structure visualization.

- `project-structure.architecture.json`: source data for the project structure visualization.
- `project-structure.html` / `project-structure.visual-check.html`: offline visualization and
  self-check pages.
- `project-structure.visual-check.{1440x900,2048x1320}.{dark,light}.png` and `.json`: visual check
  snapshots and results.

## Rules

- These are reference docs / snapshots, not build inputs. Do not regenerate snapshots unless the
  directory structure or visualization content meaningfully changes.
- Keep the naming scheme (resolution + theme) and replace the old file instead of accumulating history.
- Detailed architecture prose lives in the root `ARCHITECTURE.md`; do not duplicate large sections here.
