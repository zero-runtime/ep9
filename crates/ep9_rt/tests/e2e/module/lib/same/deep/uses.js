module.exports = [require(".."), require("../"), require("../."), require("../../same").from, require("."), require("./gone/../../../same/deep/gone/.."), __filename.slice(-8)].join();
