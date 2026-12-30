/^[a-zA-Z0-9_\/]+[.]/ { suite = $1 }
/^  [a-zA-Z0-9_]/ && suite && suite $1 !~ /(^|[.\/])DISABLED_/ { print suite $1 }
