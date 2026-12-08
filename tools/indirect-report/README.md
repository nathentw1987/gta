# Indirect argument report

Decode indirect-argument views from LARP GPU capture byte reports. The tool reports the operation index, shader label, argument-buffer address, and decoded title/host values.

## Capture

Create a capture folder, then launch LARP with these environment variables:

    $env:LARP_CAPTURE = "$env:TEMP\larp-indirect-capture"
    $env:LARP_DUMP_DRAW_BYTES = "f22a76fcb967ee59"

Create the capture folder before launching. In game, press **F7** shortly before reproducing the issue, or create a file named **now** in the capture folder. The on-demand capture records the relevant frame stretch without dumping every frame. LARP_DUMP_TARGETS=1 is not needed for this tool.

## Decode

    py -3 tools\indirect-report\indirect_report.py "$env:TEMP\larp-indirect-capture" --op 121 --shader f22a76fcb967ee59

Use --json for machine-readable output, or omit --op to list every captured indirect operation.

The title values are the argument words read from title memory when the operation was recorded. The host values are the host copy read back from the command list. A difference is important: it means the layer's copy differs from the title's source bytes. If the host copy was not read (for example, when execution was split through a GPU scratch buffer), the report preserves the title values and explains why host values are unavailable.

For a compute dispatch, the first three 32-bit little-endian words are group_count_x, group_count_y, and group_count_z.
