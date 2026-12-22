use std::env;
use std::path::Path;

use coxhup::OctagramLm;

fn main() {
    let mut args = env::args().skip(1);
    let path = args
        .next()
        .expect("usage: lm_query <model.gram> [context word ...]");
    let lm = OctagramLm::load(Path::new(&path)).expect("load grammar");
    let mut pairs = Vec::new();
    while let (Some(context), Some(word)) = (args.next(), args.next()) {
        pairs.push((context, word));
    }
    if pairs.is_empty() {
        pairs = vec![
            ("守".to_string(), "株".to_string()),
            ("守住".to_string(), "歹徒".to_string()),
            ("守株".to_string(), "待兔".to_string()),
            ("江泽民".to_string(), "同志".to_string()),
            ("江泽民".to_string(), "童稚".to_string()),
        ];
    }
    for (context, word) in pairs {
        println!(
            "{context} + {word} => {:.4} (rear {:.4})",
            lm.query(&context, &word, false),
            lm.query(&context, &word, true)
        );
    }
}
