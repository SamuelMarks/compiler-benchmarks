let collatz_steps start =
  let x = ref start in
  let steps = ref 0 in
  while !x > 1 do
    if !x mod 2 = 0 then x := !x / 2
    else x := (3 * !x) + 1;
    incr steps
  done;
  !steps

let () =
  let total = ref 0 in
  for i = 1 to 500 do
    total := !total + collatz_steps i
  done;
  Printf.printf "%d\n" !total
