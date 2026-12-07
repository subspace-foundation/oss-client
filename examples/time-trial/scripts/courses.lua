-- The courses this pack knows, by arena name. A zone adds its own: fly the
-- course with the editor (Home, then Insert at each gate, End to save) and
-- the client's script log prints the line to paste here.
--
-- Each gate is { x, y, r }: its centre and radius in world pixels (16 to a
-- tile). Gate 1 is the start, and also the finish: a lap runs from gate 1
-- through every other gate in order and back through gate 1, and the next lap
-- starts there at once. A course may instead give a `finish` gate of its own:
-- then the lap ends there, and the next one starts at gate 1 again.
--
-- An arena's entry is one course, or a list of courses: then every START is
-- drawn and the one you fly through is the course you race. Each course in a
-- list keeps its own best lap and ghost, by name, so keep names stable.
-- `credit`, if given, is shown on the panel between laps.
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

  -- "race": the Witch Doom race map, by ZiGNoTZaG (zignotzag.net), rebuilt
  -- from its render as a .lvl for the Wormhole test zone; the map itself is
  -- not in this repository. Its three courses leave the hub by the West, East
  -- and South doors, each through a START bar, and come back through a FINISH
  -- bar beside it. Gates only: traced along each route by the zone's
  -- converter (deploy/test-zone/race-source/courses.py in dare-zone).
  race = {
    {
      name = 'Witch Doom West',
      credit = 'Witch Doom map by ZiGNoTZaG',
      gates = {
        { 3912, 8540, 280 },
        { 4600, 10776, 120 },
        { 3432, 10856, 72 },
        { 1784, 12328, 72 },
        { 4120, 13832, 48 },
        { 5512, 12280, 72 },
        { 4904, 9880, 136 },
        { 6104, 10392, 72 },
        { 6520, 12696, 120 },
        { 6040, 14968, 88 },
        { 4344, 16248, 104 },
        { 1944, 16184, 160 },
        { 776, 15032, 56 },
        { 264, 13480, 152 },
        { 280, 11080, 48 },
        { 360, 8680, 136 },
        { 296, 6264, 48 },
        { 296, 3864, 160 },
        { 616, 1464, 48 },
        { 2968, 728, 48 },
        { 5144, 1688, 104 },
        { 3640, 3384, 56 },
        { 1480, 4232, 104 },
        { 888, 6632, 160 },
        { 856, 9048, 136 },
        { 2248, 10440, 72 },
        { 2920, 8568, 136 },
        { 3096, 6168, 104 },
        { 4152, 4344, 56 },
        { 6392, 4872, 104 },
        { 4760, 6104, 88 },
        { 4616, 4568, 88 },
      },
      finish = { 3808, 6824, 144 },
    },
    {
      name = 'Witch Doom East',
      credit = 'Witch Doom map by ZiGNoTZaG',
      gates = {
        { 12488, 6260, 280 },
        { 11752, 5192, 120 },
        { 12264, 2808, 88 },
        { 12008, 552, 136 },
        { 11736, 2648, 160 },
        { 10120, 4264, 48 },
        { 11128, 5880, 88 },
        { 8744, 5928, 56 },
        { 7288, 5256, 104 },
        { 9656, 5496, 88 },
        { 9832, 4760, 152 },
        { 7448, 4792, 104 },
        { 7672, 3128, 104 },
        { 6040, 1944, 120 },
        { 7240, 504, 88 },
        { 6728, 2472, 88 },
        { 8792, 1944, 88 },
        { 8584, 360, 48 },
        { 9208, 2488, 152 },
        { 7736, 4216, 104 },
        { 9736, 3336, 120 },
        { 9592, 1592, 152 },
        { 10680, 904, 104 },
        { 12600, 168, 104 },
        { 14664, 792, 120 },
        { 13944, 1976, 104 },
        { 14184, 760, 56 },
        { 13304, 2056, 136 },
        { 14504, 3848, 48 },
        { 14088, 4312, 160 },
        { 16040, 3464, 104 },
        { 14520, 4744, 160 },
        { 14376, 6200, 88 },
        { 15496, 6040, 88 },
        { 13208, 6776, 88 },
        { 14056, 7080, 136 },
        { 15864, 6056, 136 },
        { 16232, 5224, 72 },
        { 15512, 7176, 120 },
        { 13944, 8552, 152 },
      },
      finish = { 12592, 7976, 144 },
    },
    {
      name = 'Witch Doom South',
      credit = 'Witch Doom map by ZiGNoTZaG',
      gates = {
        { 9718, 9296, 300 },
        { 12008, 9288, 160 },
        { 14440, 9304, 160 },
        { 15832, 10792, 120 },
        { 13848, 10152, 104 },
        { 15368, 12024, 56 },
        { 16184, 13880, 152 },
        { 15704, 16136, 136 },
        { 15848, 13992, 120 },
        { 14792, 13336, 136 },
        { 14440, 15304, 152 },
        { 12264, 15800, 72 },
        { 9832, 15880, 160 },
        { 7416, 16008, 72 },
        { 7448, 15240, 104 },
        { 8712, 14648, 120 },
        { 10952, 15000, 136 },
        { 12504, 14712, 120 },
        { 13960, 14600, 56 },
        { 11880, 13848, 104 },
        { 13432, 13480, 120 },
        { 13304, 12008, 136 },
        { 12680, 9816, 136 },
        { 12424, 10168, 56 },
        { 11672, 11096, 56 },
        { 12456, 12376, 104 },
        { 11064, 13848, 136 },
        { 8904, 13768, 104 },
        { 6936, 14312, 104 },
        { 8216, 12600, 72 },
        { 10648, 13816, 88 },
        { 9528, 12056, 72 },
        { 10280, 13112, 72 },
        { 8392, 12056, 72 },
        { 8088, 11544, 160 },
        { 10520, 11912, 72 },
        { 12440, 11400, 72 },
        { 10200, 11128, 88 },
        { 11144, 10344, 88 },
        { 9128, 10360, 104 },
        { 6712, 10856, 120 },
        { 8136, 10184, 120 },
      },
      finish = { 6652, 9224, 72 },
    },
  },
}
