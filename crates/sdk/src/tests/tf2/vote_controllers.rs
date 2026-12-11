use super::*;

#[test]
fn a_caller_is_found_down_the_tree_and_a_broken_tree_ends() {
	// 20 at the root, 10 and 30 under it, 25 under 30; node 4 is free.
	let nodes = [
		node(1, 2, 20),
		node(NO_NODE, NO_NODE, 10),
		node(3, NO_NODE, 30),
		node(NO_NODE, NO_NODE, 25),
		node(4, 4, 0),
	];

	assert_eq!(find_caller(&nodes, 0, 25), Some(3));
	assert_eq!(find_caller(&nodes, 0, 10), Some(1));
	assert_eq!(find_caller(&nodes, 0, 26), None);
	assert_eq!(find_caller(&nodes, NO_NODE, 20), None);

	// A cycle, or a link past the nodes, finds nothing.
	let cycle = [node(1, 1, 20), node(0, 0, 10)];
	assert_eq!(find_caller(&cycle, 0, 15), None);
	assert_eq!(find_caller(&[node(9, 9, 20)], 0, 5), None);
}

fn node(left: u16, right: u16, steam_id: u64) -> VoteCallerNode {
	VoteCallerNode {
		left,
		right,
		parent: NO_NODE,
		tag: 0,
		steam_id,
		expiry: 1.0,
	}
}
