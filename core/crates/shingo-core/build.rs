fn main() {
    let protos = [
        "protos/DeviceMessages.proto",
        "protos/DeviceName.proto",
        "protos/SignalService.proto",
    ];
    prost_build::compile_protos(&protos, &["protos/"]).expect("protobuf compilation");
    for proto in protos {
        println!("cargo:rerun-if-changed={proto}");
    }
}
