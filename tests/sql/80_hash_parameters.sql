-- parse.y expr ::= VARIABLE reserves # followed by an ASCII digit.
SELECT #0;
SELECT #1;
SELECT #123;
SELECT #1name;
SELECT #01;
SELECT #9::suffix;
SELECT #name, #_1, #é, #١, #name;
SELECT :1, @1, $1, ?1;
