collatz_steps <- function(start) {
  x <- start
  steps <- 0L
  while (x > 1L) {
    if (x %% 2L == 0L) {
      x <- x %/% 2L
    } else {
      x <- 3L * x + 1L
    }
    steps <- steps + 1L
  }
  steps
}

total <- 0L
for (i in 1L:500L) {
  total <- total + collatz_steps(i)
}
cat(total, "\n", sep = "")
