# Live-body sampling on SolidCraft 0.63

Large reliefs remain blocked by the host read API. The mesh response caps a body at 8,192 vertices and 16,384 triangles. The pick command accepts at most 1,024 rays per call. Neither offers a paged height field. A sparse sample cannot establish that two surfaces match.

Run `python3 tools/probe_live_body.py /path/to/solidcraft-cli /path/to/design.sc BODY` to measure pick batches on a local design. The probe times reads only. Keep design files and results local.

A production implementation needs bounded reads of the evaluated surface with stable revision identity, explicit misses and consistent top and bottom hits. Verify both roughing and finishing grids after geometry changes before enabling export.
