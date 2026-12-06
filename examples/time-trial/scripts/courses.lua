-- The courses this pack knows, by arena name. A zone adds its own: fly the
-- course with the editor (Home, then Insert at each gate, End to save) and
-- the client's script log prints the line to paste here.
--
-- Each gate is { x, y, r }: its centre and radius in world pixels (16 to a
-- tile). Gate 1 is the start and the finish: a lap runs from gate 1 through
-- every other gate in order and back through gate 1.
return {
  -- The bundled "scf" arena: a lap of the pod in the middle of the great
  -- hall, through the two gaps in its spine and up and down the lanes beside it.
  scf = {
    name = 'Spine Loop',
    gates = {
      { 7968, 7520, 80 },
      { 8576, 6800, 80 },
      { 8576, 5360, 80 },
      { 7968, 4896, 80 },
      { 7376, 5360, 80 },
      { 7376, 6800, 80 },
    },
  },
}
