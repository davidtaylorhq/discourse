//! Runs a component's `wizer-initialize` export and writes a copy with the memory it left: `pretty_text_snapshot IN.wasm OUT.wasm`.

use wasmtime::component::types::ComponentItem;
use wasmtime::component::{Component, Linker};
use wasmtime::{Engine, Store};
use wasmtime_wizer::Wizer;

fn main() -> wasmtime::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let [_, input, output] = args.as_slice() else { wasmtime::bail!("usage: pretty_text_snapshot IN.wasm OUT.wasm") };
    let component = std::fs::read(input)?;
    let runtime = tokio::runtime::Builder::new_current_thread().build()?;
    std::fs::write(output, runtime.block_on(snapshot(&component))?)?;
    Ok(())
}

async fn snapshot(component: &[u8]) -> wasmtime::Result<Vec<u8>> {
    let mut store = Store::new(&Engine::default(), ());
    let mut wizer = Wizer::new();
    wizer.init_func("wizer-initialize");
    // The component still lifts the function, so removing its export makes the component invalid.
    wizer.keep_init_func(true);
    let (snapshot, _) = wizer.run_component(&mut store, component, async |store, component: &Component| link(store, component).await).await?;
    Ok(snapshot)
}

/// Every import traps, since the warm-up has no Ruby to answer lookups.
async fn link(store: &mut Store<()>, component: &Component) -> wasmtime::Result<wasmtime::component::Instance> {
    let mut linker = Linker::new(store.engine());
    let ty = component.component_type();
    for (interface, item) in ty.imports(store.engine()) {
        let ComponentItem::ComponentInstance(instance) = item.ty else { continue };
        let mut link = linker.instance(interface)?;
        for (name, item) in instance.exports(store.engine()) {
            if let ComponentItem::ComponentFunc(_) = item.ty {
                let message = format!("{interface}#{name} called during the warm-up");
                link.func_new(name, move |_, _, _, _| Err(wasmtime::format_err!("{message}")))?;
            }
        }
    }
    linker.instantiate_async(store, component).await
}
