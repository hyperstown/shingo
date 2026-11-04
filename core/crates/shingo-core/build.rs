fn main() {
    let protos = [
        "protos/Backups.proto",
        "protos/DeviceMessages.proto",
        "protos/DeviceName.proto",
        "protos/Groups.proto",
        "protos/SignalService.proto",
        "protos/SignalStorage.proto",
        "protos/Stickers.proto",
    ];
    prost_build::compile_protos(&protos, &["protos/"]).expect("protobuf compilation");
    for proto in protos {
        println!("cargo:rerun-if-changed={proto}");
    }
}
