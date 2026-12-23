// Standalone fake configuration-only Claude CLI for native Windows/Mac tests.
// It has no network code and uses only the fixture current directory.
use std::{env,fs,io::Write,path::PathBuf};
fn quoted(s:&str)->String{
    let mut out=String::from("\"");
    for c in s.chars(){match c{'\\'=>out.push_str("\\\\"),'"'=>out.push_str("\\\""),'\n'=>out.push_str("\\n"),'\r'=>out.push_str("\\r"),'\t'=>out.push_str("\\t"),c=>out.push(c)}}
    out.push('"');out
}
fn main(){
    let mut argv=env::args().skip(1).collect::<Vec<_>>();
    if argv.first().is_some_and(|arg| PathBuf::from(arg).file_name().is_some_and(|n| n=="cli.js")) { argv.remove(0); }
    assert_eq!(&argv[..4],["mcp","add","--scope","user"]);
    let mut i=4;
    let mut env_fields=Vec::new();
    if argv[i]=="--env"{
        let(k,v)=argv[i+1].split_once('=').unwrap();assert_eq!(k,"PIST_HOME");
        env_fields.push(format!("{}:{}",quoted(k),quoted(v)));i+=2;
    }
    assert_eq!(&argv[i..i+2],["--transport","stdio"]);
    let name=&argv[i+2];i+=3;assert!(["ted","radar","pist"].contains(&name.as_str()));
    assert_eq!(argv[i],"--");i+=1;
    let program=&argv[i];i+=1;let args=&argv[i..];assert_eq!(args[0],"mcp");
    assert!(PathBuf::from(program).is_absolute());
    assert_eq!(env::var("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC").unwrap(),"1");
    assert_eq!(env::var("DISABLE_TELEMETRY").unwrap(),"1");
    let cwd=env::current_dir().unwrap();
    let path=cwd.join(".claude.json");
    let mut log=fs::OpenOptions::new().create(true).append(true).open(cwd.join("fake-calls.txt")).unwrap();
    writeln!(log,"{name}").unwrap();
    if cwd.join(format!("fail-{name}")).exists(){std::process::exit(4);}
    let mut text=fs::read_to_string(&path).unwrap_or_else(|_|String::from("{\"mcpServers\":{}}"));
    let start=text.find("\"mcpServers\":{").unwrap()+"\"mcpServers\":{".len();
    let comma=if text.as_bytes()[start]==b'}'{""}else{","};
    let args_json=args.iter().map(|s|quoted(s)).collect::<Vec<_>>().join(",");
    let value=format!("{}:{{\"type\":\"stdio\",\"command\":{},\"args\":[{}],\"env\":{{{}}}}}{}",quoted(name),quoted(program),args_json,env_fields.join(","),comma);
    text.insert_str(start,&value);
    fs::write(path,text).unwrap();
    // Diagnostic is deliberately sensitive-looking; TED must discard it.
    eprintln!("FAKE_PRIVATE_OUTPUT_DO_NOT_EXPOSE");
}
