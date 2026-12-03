fib <- function(n) {
  if (n <= 1L) {
    return(n)
  }
  fib(n - 1L) + fib(n - 2L)
}

cat(fib(20L), "\n", sep = "")
